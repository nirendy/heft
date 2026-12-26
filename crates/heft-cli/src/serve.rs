use anyhow::{Context, Result, bail, ensure};
use chrono::Utc;
use heft_application::{
    alerts::{AlertConfig, AlertSink, StdoutSink, WebhookSink},
    explain::{Question, explain, lenses_on},
    hub::HeftHub,
    store::StateStore,
};
use heft_core::{HostId, Resource, listing::ListTarget, resources::TelemetryDetail};
use heft_remote::{build_transport, default_hosts_path, load_hosts_with_discovery};
use heft_scanner::ScanOptions;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use std::{
    collections::HashMap,
    io::Read,
    net::{SocketAddr, TcpListener},
    path::PathBuf,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use tiny_http::{Header, Request, Response, Server};

#[derive(clap::Args, Debug)]
pub(crate) struct Serve {
    #[arg(long, default_value = "127.0.0.1:3086")]
    bind: SocketAddr,
    #[arg(long, default_value = "~/.local/share/heft/hub.db")]
    db: String,
    #[arg(long,default_value_t=30,value_parser=clap::value_parser!(u64).range(1..))]
    poll_secs: u64,
    #[arg(long)]
    webhook_url: Vec<String>,
    #[arg(long, env = "HEFT_WEBHOOK_TOKEN", hide_env_values = true)]
    webhook_token: Option<String>,
    #[arg(long)]
    no_ssh_discovery: bool,
    #[arg(long)]
    hosts: Option<PathBuf>,
}

impl Serve {
    pub(crate) fn run(self) -> Result<()> {
        ensure!(
            self.bind.ip().is_loopback(),
            "use a loopback address and tunnel remote connections"
        );
        let listener = TcpListener::bind(self.bind)?;
        let addr = listener.local_addr()?;
        let db = super::expand_remote_tilde(&self.db);
        if let Some(parent) = db.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let profiles = load_hosts_with_discovery(
            &self.hosts.unwrap_or_else(default_hosts_path),
            !self.no_ssh_discovery,
        );
        let transports = profiles
            .iter()
            .map(|p| (p.id.to_string(), build_transport(p)))
            .collect();
        let mut sinks: Vec<Arc<dyn AlertSink>> = vec![Arc::new(StdoutSink)];
        for url in self.webhook_url {
            sinks.push(Arc::new(WebhookSink::new(
                url,
                self.webhook_token.clone(),
                Default::default(),
            )));
        }
        let interval = Duration::from_secs(self.poll_secs);
        let config = AlertConfig {
            poll_interval_ms: interval.as_millis().try_into()?,
            ..Default::default()
        };
        let hub = HeftHub::new(
            profiles,
            transports,
            StateStore::open(&db)?,
            sinks,
            config,
            None,
        )
        .with_poll_detail(TelemetryDetail::Full);
        let server = HubServer::new(listener, hub)?;
        let hub = server.hub.clone();
        thread::spawn(move || {
            loop {
                let summary = hub.lock().unwrap().tick(Utc::now().timestamp_millis());
                for error in summary.errors {
                    eprintln!("{error}");
                }
                thread::sleep(interval);
            }
        });
        eprintln!("Heft hub listening on http://{addr}");
        loop {
            server.serve_one()?;
        }
    }
}

pub struct HubServer {
    server: Server,
    hub: Arc<Mutex<HeftHub>>,
}
impl HubServer {
    pub fn new(listener: TcpListener, hub: HeftHub) -> Result<Self> {
        let server = Server::from_listener(listener, None).map_err(anyhow::Error::from_boxed)?;
        Ok(Self {
            server,
            hub: Arc::new(Mutex::new(hub)),
        })
    }
    pub fn serve_one(&self) -> Result<()> {
        let mut req = self.server.recv()?;
        let (status, data) = match self.route(&mut req) {
            Ok(Some(data)) => (200, data),
            Ok(None) => (404, br#"{"error":"unknown route"}"#.to_vec()),
            Err(e) => (400, serde_json::to_vec(&json!({"error":e.to_string()}))?),
        };
        let response = Response::from_data(data)
            .with_status_code(status)
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap());
        if let Err(e) = req.respond(response) {
            eprintln!("hub response: {e}");
        }
        Ok(())
    }

    fn route(&self, req: &mut Request) -> Result<Option<Vec<u8>>> {
        let (path, query) = req.url().split_once('?').unwrap_or((req.url(), ""));
        let params: HashMap<_, _> = form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect();
        let param = |key: &str| params.get(key).map(String::as_str);
        let host = param("host");
        let now = Utc::now().timestamp_millis();
        let hub = || self.hub.lock().unwrap();
        let data = match (req.method().as_str(), path) {
            ("GET", "/health") => serde_json::to_vec(
                &json!({"ok":true,"version":env!("CARGO_PKG_VERSION"),"hosts":hub().profiles().len()}),
            )?,
            ("GET", "/v1/hosts") => serde_json::to_vec(&hub().profiles())?,
            ("GET", "/v1/status") => {
                let detail = match param("detail").unwrap_or("summary") {
                    "summary" => TelemetryDetail::Summary,
                    "full" => TelemetryDetail::Full,
                    _ => bail!("expected summary or full"),
                };
                serde_json::to_vec(&hub().query_status(
                    host,
                    param("live").unwrap_or("false").parse()?,
                    detail,
                )?)?
            }
            ("GET", "/v1/history") => serde_json::to_vec(&hub().query_history(
                host.context("missing host")?,
                param("since_ms").unwrap_or("0").parse()?,
            )?)?,
            ("GET", "/v1/drift") => serde_json::to_vec(&hub().query_drift(
                host,
                now,
                param("days").unwrap_or("7").parse()?,
            ))?,
            ("GET", "/v1/lenses") => {
                serde_json::to_vec(&hub().query_lenses(host.unwrap_or("local"))?)?
            }
            ("GET", "/v1/explain") => {
                let id = HostId::from(host.unwrap_or("local"));
                let (lenses, transport) = {
                    let hub = hub();
                    (hub.engine()?, hub.transport(id.as_str())?)
                };
                let resource = param("resource").map(|name| {
                    let known = Resource::ALL.into_iter().find(|r| r.as_str() == name);
                    known.context("unknown resource")
                });
                let question = Question {
                    target: param("target").context("missing target")?,
                    resource: resource.transpose()?,
                    dimension: param("dimension"),
                };
                let lenses = lenses_on(&lenses, &id, transport.as_ref())?;
                serde_json::to_vec(&explain(&lenses, transport.as_ref(), question, None)?)?
            }
            ("GET", "/v1/snapshots") => serde_json::to_vec(&hub().list_snapshots(host)?)?,
            ("POST", "/v1/tag") => {
                #[derive(Deserialize)]
                struct Tag {
                    dim: String,
                    path: String,
                    value: serde_json::Value,
                    #[serde(default)]
                    only_on: Option<HostId>,
                    #[serde(default)]
                    apply: bool,
                }
                let t: Tag = body(req)?;
                let value: Option<String> = serde_json::from_value(t.value)?;
                let only_on = t.only_on.as_ref();
                serde_json::to_vec(&hub().set_tag(
                    &t.dim,
                    &t.path,
                    value.as_deref(),
                    only_on,
                    t.apply,
                )?)?
            }
            ("POST", "/v1/note") => {
                #[derive(Deserialize)]
                struct Note {
                    dim: String,
                    path: String,
                    note: Option<String>,
                    #[serde(default)]
                    only_on: Option<HostId>,
                    #[serde(default)]
                    apply: bool,
                }
                let n: Note = body(req)?;
                let only_on = n.only_on.as_ref();
                serde_json::to_vec(&hub().set_note(
                    &n.dim,
                    &n.path,
                    n.note.as_deref(),
                    only_on,
                    n.apply,
                )?)?
            }
            ("POST", "/v1/list") => {
                #[derive(Deserialize)]
                struct List {
                    host: String,
                    target: ListTarget,
                }
                let request: List = body(req)?;
                let transport = hub().transport(&request.host)?;
                serde_json::to_vec(&transport.list(&request.target))?
            }
            ("POST", "/v1/scan") => {
                #[derive(Deserialize)]
                struct Scan {
                    host: String,
                    path: String,
                    max_depth: usize,
                    include_hidden: bool,
                }
                let s: Scan = body(req)?;
                let options = ScanOptions {
                    max_depth: s.max_depth,
                    include_hidden: s.include_hidden,
                    ..Default::default()
                };
                let report = hub().scan(&s.host, &s.path, &options)?;
                serde_json::to_vec(&report)?
            }
            _ => return Ok(None),
        };
        Ok(Some(data))
    }
}
fn body<T: DeserializeOwned>(req: &mut Request) -> Result<T> {
    ensure!(
        req.headers().iter().any(|h| h.field.equiv("Content-Type")
            && h.value.as_str().split(';').next() == Some("application/json")),
        "expected application/json"
    );
    let mut bytes = Vec::new();
    req.as_reader().take(65537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65536, "request too large");
    Ok(serde_json::from_slice(&bytes)?)
}

use crate::{AgentStatus, HostTransport, ScanReport, TelemetryReport};
use anyhow::{Context, Result, bail};
use heft_core::{
    action::{Action, ActionError, ActionOutcome, ActionProgress},
    dupes::DuplicateReport,
    listing::{ListError, ListOutcome, ListTarget},
    resources::{TelemetryDetail, TelemetrySnapshot},
    tree::DiskTree,
};
use heft_scanner::{ScanOptions, ScanProgress};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{sync::Arc, time::Duration};

pub struct HubClient {
    base: String,
    agent: ureq::Agent,
}
impl HubClient {
    pub fn new(url: &str) -> Self {
        Self {
            base: url.trim_end_matches('/').into(),
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(30)))
                .http_status_as_error(false)
                .max_redirects(0)
                .build()
                .into(),
        }
    }
    pub fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        host: Option<&str>,
        params: &[(&str, &str)],
    ) -> Result<T> {
        let mut req = self
            .agent
            .get(format!("{}{path}", self.base))
            .query_pairs(params.iter().copied());
        if let Some(id) = host {
            req = req.query("host", id);
        }
        Self::decode(req.call()?)
    }
    pub fn post<T: DeserializeOwned>(&self, path: &str, data: impl Serialize) -> Result<T> {
        let response = self
            .agent
            .post(format!("{}{path}", self.base))
            .config()
            .timeout_global(Some(Duration::from_secs(1800)))
            .build()
            .send_json(data)?;
        Self::decode(response)
    }
    fn decode<T: DeserializeOwned>(mut response: ureq::http::Response<ureq::Body>) -> Result<T> {
        let status = response.status();
        if !status.is_success() {
            let message = response.body_mut().read_to_string().unwrap_or_default();
            bail!("hub returned {status}: {message}");
        }
        Ok(serde_json::from_reader(std::io::BufReader::new(
            response.body_mut().as_reader(),
        ))?)
    }
}

pub struct HubClientTransport {
    hub: HubClient,
    host: String,
}
impl HubClientTransport {
    pub fn new(url: &str, host: impl ToString) -> Self {
        Self {
            hub: HubClient::new(url),
            host: host.to_string(),
        }
    }
}

impl HostTransport for HubClientTransport {
    fn ensure_agent(&self, _: &mut dyn FnMut(&str)) -> Result<AgentStatus> {
        let hosts: Vec<crate::HostProfile> = self.hub.get("/v1/hosts", None, &[])?;
        anyhow::ensure!(
            hosts.iter().any(|h| h.id.as_str() == self.host),
            "unknown hub host {}",
            self.host
        );
        Ok(AgentStatus::Ready("hub".into()))
    }
    fn poll_telemetry(&self, detail: TelemetryDetail) -> Result<TelemetryReport> {
        #[derive(Deserialize)]
        struct Status {
            cached_snapshot: Option<TelemetrySnapshot>,
            error: Option<String>,
            used_agent: bool,
        }
        let detail = match detail {
            TelemetryDetail::Summary => "summary",
            TelemetryDetail::Full => "full",
        };
        let rows: Vec<Status> = self.hub.get(
            "/v1/status",
            Some(&self.host),
            &[("live", "false"), ("detail", detail)],
        )?;
        let row = rows.into_iter().next().context("unknown hub host")?;
        if let Some(error) = row.error {
            bail!("{error}")
        }
        Ok(TelemetryReport {
            snapshot: row
                .cached_snapshot
                .context("hub telemetry not yet available")?,
            used_agent: row.used_agent,
        })
    }
    fn scan_disk(
        &self,
        path: &str,
        options: &ScanOptions,
        _: Arc<ScanProgress>,
        on_progress: &mut dyn FnMut(u64, u64, &str),
        _: &(dyn Fn(DiskTree) + Send + Sync),
    ) -> Result<ScanReport> {
        let report: ScanReport = self.hub.post(
            "/v1/scan",
            serde_json::json!({
                "host":self.host,
                "path":path,
                "max_depth":options.max_depth,
                "include_hidden":options.include_hidden,
            }),
        )?;
        on_progress(
            report.tree.total_files(),
            report.tree.total_bytes(),
            &report.tree.root_path,
        );
        Ok(report)
    }
    fn list(&self, target: &ListTarget) -> ListOutcome {
        let request = serde_json::json!({"host": self.host, "target": target});
        let answer: Result<ListOutcome> = self.hub.post("/v1/list", request);
        answer.unwrap_or_else(|error| Err(ListError::System(error.to_string())))
    }
    fn find_dupes(&self, _: &str, _: u64) -> Result<DuplicateReport> {
        bail!("duplicate scans are unavailable through the hub")
    }
    fn execute(&self, _: Action, _: &ActionProgress) -> ActionOutcome {
        Err(ActionError::HubReadOnly)
    }
}

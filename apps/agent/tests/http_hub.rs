use anyhow::Result;
use heft_application::{alerts::RecordingSink, hub::HeftHub, store::StateStore};
use heft_cli::HubServer;
use heft_core::{
    HostId,
    action::{Action, ActionOutcome},
    dupes::DuplicateReport,
    listing::{ListError, ListOutcome, ListTarget},
    resources::*,
    tree::DiskTree,
};
use heft_remote::{
    AgentStatus, HostKind, HostProfile, HostTransport, HubClient, ScanReport, TelemetryReport,
    build_transport_with_hub,
};
use heft_scanner::{ScanOptions, ScanProgress};
use serde_json::{Value, json};
use std::{
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

#[derive(Default)]
struct FakeTransport(AtomicUsize);
impl HostTransport for FakeTransport {
    fn poll_telemetry(&self, _: TelemetryDetail) -> Result<TelemetryReport> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(TelemetryReport {
            used_agent: true,
            snapshot: TelemetrySnapshot {
                timestamp_ms: 123,
                host: HostInfo {
                    id: HostId::LOCAL,
                    label: "fake".into(),
                    hostname: "demo".into(),
                    core_count: 1,
                    total_memory: 1024,
                    is_remote: true,
                    ..Default::default()
                },
                ..Default::default()
            },
        })
    }
    fn scan_disk(
        &self,
        path: &str,
        options: &ScanOptions,
        progress: Arc<ScanProgress>,
        _: &mut dyn FnMut(u64, u64, &str),
        _: &(dyn Fn(DiskTree) + Send + Sync),
    ) -> Result<ScanReport> {
        assert_eq!(options.max_depth, 3);
        assert!(!options.include_hidden);
        Ok(ScanReport {
            tree: heft_scanner::scan_disk(path.as_ref(), options, progress)?,
            used_agent: true,
        })
    }
    fn list(&self, target: &ListTarget) -> ListOutcome {
        heft_scanner::list(target)
    }
    fn ensure_agent(&self, _: &mut dyn FnMut(&str)) -> Result<AgentStatus> {
        unreachable!()
    }
    fn find_dupes(&self, _: &str, _: u64) -> Result<DuplicateReport> {
        unreachable!()
    }
    fn execute(&self, _: Action) -> ActionOutcome {
        unreachable!()
    }
}

#[test]
fn hub_http_and_cli_share_warm_telemetry_and_persist_scans() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lens = tmp.path().join("lenses.yaml");
    let fake = Arc::new(FakeTransport::default());
    let id = HostId::ssh("demo+one");
    let host = id.as_str();
    let profile = HostProfile {
        id: id.clone(),
        kind: HostKind::Ssh {
            target: "demo+one".into(),
            user: None,
            port: None,
            identity_file: None,
            default_path: "~".into(),
        },
        ..HostProfile::local()
    };
    let mut hub = HeftHub::new(
        vec![profile.clone()],
        [(host.into(), fake.clone() as Arc<dyn HostTransport>)].into(),
        StateStore::open_in_memory()?,
        vec![Arc::new(RecordingSink::default())],
        Default::default(),
        Some(lens.clone()),
    )
    .with_snapshot_dir(tmp.path().join("snapshots"));
    assert_eq!(hub.tick(chrono::Utc::now().timestamp_millis()).recorded, 1);
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}", listener.local_addr()?);
    let server = HubServer::new(listener, hub)?;
    let worker = std::thread::spawn(move || -> Result<()> {
        for _ in 0..23 {
            server.serve_one()?;
        }
        Ok(())
    });
    let api = HubClient::new(&url);
    let get = |route: &str| api.get::<Value>(route, Some(host), &[]);
    assert_eq!(get("/health")?["hosts"], 1);
    assert_eq!(get("/v1/hosts")?[0]["id"], host);
    assert!(get("/v1/status")?[0]["latest"]["ts_ms"].is_number());
    assert_eq!(get("/v1/history")?["raw"].as_array().unwrap().len(), 1);
    assert_eq!(get("/v1/drift")?[0]["host_id"], host);
    let transport = build_transport_with_hub(&profile, Some(&url));
    let mut history = TelemetryHistory::new(10);
    for detail in [TelemetryDetail::Summary, TelemetryDetail::Full] {
        let snapshot = transport.poll_telemetry(detail)?.snapshot;
        assert_eq!(snapshot.host.id, id);
        history.push(snapshot);
    }
    assert_eq!(history.len(), 1);
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_heft-agent"))
        .env("HEFT_HUB_URL", &url)
        .args(["--json", "status", "--host", host])
        .output()?;
    assert!(output.status.success(), "{:?}", output.stderr);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout)?[0]["profile"]["id"],
        host
    );
    assert_eq!(fake.0.load(Ordering::Relaxed), 1);
    let _: Value = api.post(
        "/v1/tag",
        json!({"dim":"Decision","path":"/tmp/test","value":"Keep","apply":true}),
    )?;
    assert!(lens.exists());
    let note = |args: &[&str]| -> Result<Value> {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_heft-agent"))
            .args(["--hub", &url, "--json", "note"])
            .args(args)
            .output()?;
        assert!(output.status.success(), "{:?}", output.stderr);
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let saved = note(&["set", "/tmp/test", "Decision", "Still in use", "--apply"])?;
    assert_eq!(saved["mark"], "Keep");
    assert_eq!(note(&["list"])?["notes"][0]["note"], "Still in use");
    let _: Value = api.post(
        "/v1/tag",
        json!({"dim":"Decision","path":"/tmp/test","value":"Drop","only_on":host,"apply":true}),
    )?;
    let explained = std::process::Command::new(env!("CARGO_BIN_EXE_heft-agent"))
        .env("HEFT_HUB_URL", &url)
        .args([
            "explain",
            "/tmp/test",
            "--host",
            host,
            "--dimension",
            "Decision",
        ])
        .output()?;
    let explained = String::from_utf8(explained.stdout)?;
    assert!(explained.contains("Decision = Drop"), "{explained}");
    assert!(
        explained.contains("a rule for this host wins"),
        "{explained}"
    );
    let only = ["set", "/tmp/test", "Decision", "Not needed there"];
    let only = note(&[&only[..], &["--only-on", host, "--apply"]].concat())?;
    assert_eq!(
        (&only["mark"], &only["after"]),
        (&"Drop".into(), &"Not needed there".into())
    );
    assert_eq!(note(&["list"])?["notes"].as_array().unwrap().len(), 2);
    let dir = tmp.path().join("data");
    std::fs::create_dir(&dir)?;
    std::fs::write(dir.join("file"), b"hello")?;
    std::fs::write(dir.join(".hidden"), b"hidden")?;
    let scan = transport.scan_disk(
        dir.to_str().unwrap(),
        &ScanOptions {
            max_depth: 3,
            include_hidden: false,
            ..Default::default()
        },
        Arc::default(),
        &mut |_, _, _| {},
        &|_| {},
    )?;
    assert_eq!(scan.tree.total_files(), 1);
    let listed = transport.list(&ListTarget::Folder(dir.to_str().unwrap().into()));
    assert_eq!(listed.map(|entries| entries.len()), Ok(2));
    let missing = transport.list(&ListTarget::Folder("/no/such/folder".into()));
    assert_eq!(missing, Err(ListError::NotFound));
    let snapshots = get("/v1/snapshots")?;
    assert_eq!(snapshots.as_array().unwrap().len(), 1);
    let lenses = get("/v1/lenses")?;
    assert_eq!(lenses["latest_scan"]["snapshot_id"], snapshots[0]["id"]);
    assert_eq!(lenses["latest_scan"]["total_bytes"], 5);
    worker.join().unwrap()?;
    Ok(())
}

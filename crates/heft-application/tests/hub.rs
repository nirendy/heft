use anyhow::Result;
use heft_application::{alerts::*, hub::HeftHub, store::*};
use heft_core::{
    action::{Action, ActionOutcome},
    dupes::DuplicateReport,
    resources::*,
    tree::DiskTree,
};
use heft_remote::{AgentStatus, HostProfile, HostTransport, ScanReport, TelemetryReport};
use heft_scanner::{ScanOptions, ScanProgress};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const H: i64 = 3_600_000;
const D: i64 = 24 * H;
const G: u64 = 1 << 30;

fn sample(ts_ms: i64, free: u64, cpu_pct: f64) -> Sample {
    Sample {
        ts_ms,
        cpu_pct,
        root_free_bytes: Some(free * G),
        root_total_bytes: Some(100 * G),
        mem_used_bytes: cpu_pct as u64 * G,
        mem_total_bytes: 100 * G,
        ..Default::default()
    }
}
fn scan(host: &str, t: i64, n: u64) -> ScanSummary {
    ScanSummary {
        host_id: host.into(),
        snapshot_id: t.to_string(),
        ts_ms: t,
        root_path: "/".into(),
        unclassified_bytes: n,
        lens_totals_json: serde_json::json!({"cache":42}),
        ..Default::default()
    }
}
#[test]
fn resolutions_expire_independently_and_baselines_are_weighted() -> Result<()> {
    let mut db = StateStore::open_in_memory()?;
    for s in [sample(1, 50, 10.), sample(2, 40, 20.), sample(H, 30, 60.)] {
        db.record_telemetry("a", &s)?
    }
    db.record_telemetry("b", &sample(1, 1, 100.))?;
    db.rollup_and_prune(D)?;
    let history = db.query_history("a", 0)?;
    assert_eq!(history.raw.len(), 3);
    assert_eq!(history.hourly.len(), 2);
    assert_eq!(history.hourly[0].cpu_avg, 15.);
    assert_eq!(history.daily[0].sample_count, 3);
    assert_eq!(history.daily[0].root_free_min_bytes, Some(30 * G));
    assert_eq!(history.daily[0].cpu_avg, 30.);
    let b = db.compute_baseline("a", 2 * D)?.unwrap();
    assert_eq!(
        (b.sample_count, b.cpu_max, b.mem_max_bytes),
        (3, 60., 60 * G)
    );
    db.rollup_and_prune(2 * D + 2)?;
    assert_eq!(db.query_history("a", 0)?.raw.len(), 2);
    db.rollup_and_prune(3 * D)?;
    assert!(db.query_history("a", 0)?.raw.is_empty());
    assert_eq!(db.query_history("a", 0)?.hourly[0].sample_count, 2);
    db.rollup_and_prune(31 * D)?;
    assert!(db.query_history("a", 0)?.hourly.is_empty());
    assert_eq!(db.compute_baseline("a", 2 * D)?, Some(b));
    db.rollup_and_prune(366 * D)?;
    assert!(db.query_history("a", 0)?.daily.is_empty());
    Ok(())
}
#[test]
fn scan_retention_is_host_scoped() -> Result<()> {
    let mut db = StateStore::open_in_memory()?;
    for s in [scan("a", 1, 3), scan("a", 2, 7), scan("b", 2, 9)] {
        db.record_scan_summary(&s)?
    }
    assert_eq!(db.query_scan_summaries("a", 1)?, [scan("a", 2, 7)]);
    db.rollup_and_prune(365 * D + 2)?;
    assert_eq!(db.query_scan_summaries("a", 10)?, [scan("a", 2, 7)]);
    assert_eq!(db.query_scan_summaries("b", 10)?, [scan("b", 2, 9)]);
    Ok(())
}
#[test]
fn alerts_suppress_duplicates_keep_unknown_and_clear_recoveries() -> Result<()> {
    let config = AlertConfig {
        cooldown_ms: 100,
        ..Default::default()
    };
    let baseline = HostBaseline {
        sample_count: 50,
        cpu_avg: 10.,
        mem_avg_bytes: G as f64 * 10.,
        ..Default::default()
    };
    let old = sample(0, 50, 10.);
    let low = sample(H, 5, 80.);
    let eval = |t, s, fail, states: &[AlertStateEntry]| {
        evaluate_short_term_drift(
            "a",
            t,
            Observations {
                latest: s,
                baseline: Some(&baseline),
                prev_hour_sample: Some(&old),
                consecutive_failures: fail,
            },
            &config,
            states,
        )
    };
    let (events, states) = eval(1, Some(&low), 0, &[]);
    assert_eq!(
        events.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [
            AlertKind::DiskLowFree,
            AlertKind::DiskSuddenJump,
            AlertKind::ResourceBaselineSpike
        ]
    );
    let mut db = StateStore::open_in_memory()?;
    db.save_alert_state(&states)?;
    let saved = db.load_alert_state("a")?;
    assert!(states.iter().all(|s| saved.contains(s)));
    assert!(db.load_alert_state("b")?.is_empty());
    assert!(eval(2, Some(&low), 0, &saved).0.is_empty());
    assert_eq!(eval(101, Some(&low), 0, &saved).0.len(), 3);
    let (events, states) = eval(3, None, 3, &saved);
    assert_eq!(events[0].kind, AlertKind::HostUnreachable);
    assert!(states.iter().all(|s| s.active));
    let (_, states) = eval(4, Some(&old), 0, &states);
    assert!(states.iter().all(|s| !s.active));
    assert_eq!(eval(5, Some(&low), 0, &states).0.len(), 3);
    Ok(())
}
#[test]
fn independent_spikes_and_missing_disk() {
    let config = AlertConfig::default();
    let baseline = HostBaseline {
        sample_count: 100,
        ..Default::default()
    };
    for s in [
        Sample {
            cpu_pct: 90.,
            ..Default::default()
        },
        Sample {
            mem_used_bytes: 4 * G,
            ..Default::default()
        },
        Sample {
            swap_used_bytes: 2 * G,
            ..Default::default()
        },
    ] {
        let (events, _) = evaluate_short_term_drift(
            "a",
            D,
            Observations {
                latest: Some(&s),
                baseline: Some(&baseline),
                ..Observations::default()
            },
            &config,
            &[],
        );
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, AlertKind::ResourceBaselineSpike);
    }
}
#[test]
fn adjacent_windows_compare_only_matching_roots_after_compaction() -> Result<()> {
    for days in [7, 30] {
        let now = 100 * D;
        let mut db = StateStore::open_in_memory()?;
        let earlier = now - (i64::from(days) + 3) * D;
        let recent = now - 3 * D;
        db.record_telemetry("a", &sample(earlier, 80, 10.))?;
        db.record_telemetry("a", &sample(recent, 50, 20.))?;
        db.record_scan_summary(&scan("a", earlier, 70))?;
        db.record_scan_summary(&ScanSummary {
            root_path: "/tmp".into(),
            ..scan("a", earlier + 1, 1000)
        })?;
        db.record_scan_summary(&scan("a", recent, 50))?;
        db.rollup_and_prune(now)?;
        let r = compute_long_term_drift(&db, "a", now, days)?;
        assert_eq!(r.cpu_shift_pct, Some(10.));
        assert_eq!(r.mem_shift_bytes, Some((10 * G) as f64));
        assert_eq!(r.disk_growth_bytes, Some((30 * G) as i64));
        assert_eq!(
            r.disk_bytes_per_day,
            Some((30 * G) as f64 / f64::from(days))
        );
        assert_eq!(r.unclassified_growth_bytes, Some(-20));
    }
    Ok(())
}
#[derive(Default)]
struct FakeTransport {
    calls: Mutex<Vec<TelemetryDetail>>,
    offline: AtomicBool,
}
impl HostTransport for FakeTransport {
    fn poll_telemetry(&self, d: TelemetryDetail) -> Result<TelemetryReport> {
        self.calls.lock().unwrap().push(d);
        anyhow::ensure!(!self.offline.load(Ordering::Relaxed), "offline");
        Ok(TelemetryReport {
            used_agent: true,
            snapshot: TelemetrySnapshot {
                timestamp_ms: 999,
                host: HostInfo {
                    id: heft_core::HostId::LOCAL,
                    label: "local".into(),
                    hostname: String::new(),
                    os: String::new(),
                    arch: String::new(),
                    cpu_brand: String::new(),
                    core_count: 1,
                    total_memory: G,
                    boot_id: None,
                    is_remote: false,
                },
                cpu: Default::default(),
                memory: Default::default(),
                network: None,
                volumes: vec![DiskVolumeInfo {
                    name: String::new(),
                    mount_point: "/".into(),
                    fs_type: String::new(),
                    total_bytes: 100 * G,
                    available_bytes: G,
                    used_bytes: 99 * G,
                }],
                processes: vec![],
            },
        })
    }
    fn ensure_agent(&self, _: &mut dyn FnMut(&str)) -> Result<AgentStatus> {
        unreachable!()
    }
    fn scan_disk(
        &self,
        _: &str,
        _: &ScanOptions,
        _: Arc<ScanProgress>,
        _: &mut dyn FnMut(u64, u64, &str),
        _: &(dyn Fn(DiskTree) + Send + Sync),
    ) -> Result<ScanReport> {
        unreachable!()
    }
    fn find_dupes(&self, _: &str, _: u64) -> Result<DuplicateReport> {
        unreachable!()
    }
    fn execute(&self, _: Action) -> ActionOutcome {
        unreachable!()
    }
}
fn hub(
    db: StateStore,
    f: Arc<FakeTransport>,
    sink: Arc<RecordingSink>,
    path: Option<std::path::PathBuf>,
) -> HeftHub {
    HeftHub::new(
        vec![HostProfile::local()],
        HashMap::from([("local".into(), f as Arc<dyn HostTransport>)]),
        db,
        vec![sink],
        AlertConfig {
            poll_interval_ms: 10,
            failure_threshold: 2,
            ..Default::default()
        },
        path,
    )
}
#[test]
fn hub_schedules_records_deduplicates_and_separates_live_reads() -> Result<()> {
    let f = Arc::new(FakeTransport::default());
    let sink = Arc::new(RecordingSink::default());
    let mut hub = hub(StateStore::open_in_memory()?, f.clone(), sink.clone(), None);
    assert_eq!(hub.tick(D).recorded, 1);
    assert_eq!(hub.tick(D + 1).polled, 0);
    assert_eq!(hub.tick(D + 10).recorded, 1);
    assert_eq!(sink.events().len(), 1);
    assert_eq!(sink.events()[0].kind, AlertKind::DiskLowFree);
    let status = hub
        .query_status(Some("local"), false, TelemetryDetail::Full)?
        .pop()
        .unwrap();
    assert_eq!(status.latest.unwrap().ts_ms, D + 10);
    assert_eq!(status.baseline.unwrap().sample_count, 2);
    assert!(
        hub.query_status(None, true, TelemetryDetail::Full)?[0]
            .live_snapshot
            .is_some()
    );
    assert_eq!(
        *f.calls.lock().unwrap(),
        [
            TelemetryDetail::Summary,
            TelemetryDetail::Summary,
            TelemetryDetail::Full
        ]
    );
    assert_eq!(hub.query_history("local", 0)?.raw.len(), 2);
    assert_eq!(
        hub.query_drift(None, D + 10, 7)[0]
            .recent
            .as_ref()
            .unwrap()
            .sample_count,
        2
    );
    f.offline.store(true, Ordering::Relaxed);
    assert_eq!(hub.tick(D + 20).failed, 1);
    assert_eq!(hub.tick(D + 30).polled, 0);
    assert_eq!(hub.tick(D + 40).alerts[0].kind, AlertKind::HostUnreachable);
    f.offline.store(false, Ordering::Relaxed);
    assert_eq!(hub.tick(D + 80).recorded, 1);
    assert_eq!(hub.tick(D + 90).recorded, 1);
    assert_eq!(sink.events().len(), 2);
    Ok(())
}
#[test]
fn restart_preserves_cooldown_and_preview_does_not_write() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("state.db");
    let lens = dir.path().join("lens.yaml");
    let sink = Arc::new(RecordingSink::default());
    for t in [D, D + 10] {
        let mut h = hub(
            StateStore::open(&db)?,
            Arc::default(),
            sink.clone(),
            Some(lens.clone()),
        );
        assert!(h.tick(t).errors.is_empty());
        h.tag_path("Decision", "/tmp/test", "Keep", false)?;
        assert!(!lens.exists());
    }
    assert_eq!(sink.events().len(), 1);
    let mut h = hub(StateStore::open(&db)?, Arc::default(), sink, Some(lens));
    h.tag_path("Decision", "/tmp/test", "Keep", true)?;
    assert!(
        h.query_lenses("local")?.config.dimensions.iter().any(
            |d| d.dimension == "Decision" && d.marks["Keep"].contains(&"/tmp/test".to_string())
        )
    );
    Ok(())
}

#[test]
fn webhook_posts_json_and_auth_headers() -> Result<()> {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/alert", listener.local_addr()?);
    let server = std::thread::spawn(move || -> Result<_> {
        let (mut stream, _) = listener.accept()?;
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
        let mut reader = BufReader::new(&mut stream);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            anyhow::ensure!(reader.read_line(&mut line)? > 0, "incomplete headers");
            if line == "\r\n" {
                break;
            }
            headers.push_str(&line.to_ascii_lowercase());
        }
        let len: usize = headers
            .lines()
            .find_map(|l| l.strip_prefix("content-length: "))
            .unwrap()
            .parse()?;
        let mut body = vec![0; len];
        reader.read_exact(&mut body)?;
        stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")?;
        Ok((headers, serde_json::from_slice::<AlertEvent>(&body)?))
    });
    let sink = WebhookSink::new(
        url,
        Some("token".into()),
        [("X-Route".into(), "ops".into())].into(),
    );
    let event = AlertEvent {
        host_id: "a".into(),
        ts_ms: D,
        kind: AlertKind::DiskLowFree,
        detail: serde_json::json!({"free":4}),
    };
    sink.send(&event).map_err(anyhow::Error::msg)?;
    let (headers, received) = server.join().unwrap()?;
    assert!(headers.starts_with("post /alert "));
    assert!(headers.contains("authorization: bearer token"));
    assert!(headers.contains("x-route: ops"));
    assert_eq!(received, event);
    Ok(())
}

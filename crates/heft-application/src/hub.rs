use crate::alerts::{
    AlertConfig, AlertEvent, AlertSink, DriftReport, HostBaseline, Observations,
    compute_long_term_drift, evaluate_short_term_drift,
};
use crate::explain::{home_of, lenses_on};
use crate::store::{HOUR, History, Sample, ScanSummary, StateStore};
use anyhow::{Context, Result, ensure};
use heft_core::{
    HostId,
    resources::{TelemetryDetail, TelemetrySnapshot},
    snapshot::SnapshotMeta,
};
use heft_lenses::{
    LensConfig, LensEngine, MarkedPlace, RuleScope, check_literal_path, default_lens_config_path,
    load_or_create_config, starter_config,
};
use heft_remote::{HostProfile, HostTransport, ScanReport, TelemetryReport};
use heft_scanner::SnapshotStore;
use serde::Serialize;
use std::{collections::HashMap, path::PathBuf, sync::Arc};

#[derive(Debug, Default, Serialize)]
pub struct TickSummary {
    pub polled: usize,
    pub recorded: usize,
    pub failed: usize,
    pub alerts: Vec<AlertEvent>,
    pub errors: Vec<String>,
}
#[derive(Debug, Serialize)]
pub struct HostStatus {
    pub profile: HostProfile,
    pub latest: Option<Sample>,
    pub cached_snapshot: Option<TelemetrySnapshot>,
    pub used_agent: bool,
    pub live_snapshot: Option<TelemetrySnapshot>,
    pub baseline: Option<HostBaseline>,
    pub consecutive_failures: u32,
    pub error: Option<String>,
}
#[derive(Debug, Serialize)]
pub struct HostLenses {
    pub config: LensConfig,
    pub latest_scan: Option<ScanSummary>,
}

struct Host {
    profile: HostProfile,
    transport: Option<Arc<dyn HostTransport>>,
    cached: Option<TelemetryReport>,
    next_ms: i64,
    failures: u32,
    error: Option<String>,
}
impl Host {
    fn id(&self) -> &str {
        self.profile.id.as_str()
    }
    fn poll(&self, detail: TelemetryDetail) -> Result<TelemetryReport> {
        let mut s = self
            .transport
            .as_ref()
            .context("missing host transport")?
            .poll_telemetry(detail)?;
        s.snapshot.host.id = self.profile.id.clone();
        Ok(s)
    }
}

struct NamedHost {
    id: HostId,
    home: Option<String>,
}

fn place_on<'a>(
    host: Option<&'a NamedHost>,
    pattern: &'a str,
    own_home: &'a str,
) -> (MarkedPlace<'a>, RuleScope) {
    let place = |id, home| MarkedPlace {
        pattern,
        host: id,
        home,
    };
    match host {
        Some(host) => {
            let home = host.home.as_deref().unwrap_or(own_home);
            (place(&host.id, home), RuleScope::ThisHost)
        }
        None => (place(&HostId::LOCAL, own_home), RuleScope::EveryHost),
    }
}

pub struct HeftHub {
    hosts: Vec<Host>,
    store: StateStore,
    sinks: Vec<Arc<dyn AlertSink>>,
    config: AlertConfig,
    lens_path: PathBuf,
    snapshot_dir: PathBuf,
    detail: TelemetryDetail,
    maintenance_ms: i64,
}
impl HeftHub {
    pub fn new(
        profiles: Vec<HostProfile>,
        transports: HashMap<String, Arc<dyn HostTransport>>,
        store: StateStore,
        sinks: Vec<Arc<dyn AlertSink>>,
        config: AlertConfig,
        lens_path: Option<PathBuf>,
    ) -> Self {
        let hosts = profiles
            .into_iter()
            .map(|profile| Host {
                transport: transports.get(profile.id.as_str()).cloned(),
                profile,
                cached: None,
                next_ms: i64::MIN,
                failures: 0,
                error: None,
            })
            .collect();
        Self {
            hosts,
            store,
            sinks,
            config,
            lens_path: lens_path.unwrap_or_else(default_lens_config_path),
            snapshot_dir: SnapshotStore::default_dir(),
            detail: TelemetryDetail::Summary,
            maintenance_ms: i64::MIN,
        }
    }
    pub fn with_poll_detail(mut self, detail: TelemetryDetail) -> Self {
        self.detail = detail;
        self
    }
    pub fn with_snapshot_dir(mut self, dir: PathBuf) -> Self {
        self.snapshot_dir = dir;
        self
    }
    pub fn profiles(&self) -> Vec<&HostProfile> {
        self.hosts.iter().map(|h| &h.profile).collect()
    }

    pub fn transport(&self, host_id: &str) -> Result<Arc<dyn HostTransport>> {
        let wanted = HostId::from(host_id);
        let mut hosts = self.hosts.iter();
        let host = hosts.find(|host| host.profile.id.name() == wanted.name());
        let host = host.with_context(|| format!("unknown host {host_id}"))?;
        host.transport.clone().context("missing host transport")
    }

    pub fn scan(
        &self,
        id: &str,
        path: &str,
        options: &heft_scanner::ScanOptions,
    ) -> Result<ScanReport> {
        use heft_core::snapshot::{CaptureData, HostSnapshot, SnapshotScope};
        ensure!(!path.trim().is_empty(), "empty scan path");
        let host = self.selected(Some(id)).next().context("unknown host")?;
        let transport = host.transport.as_ref().context("missing host transport")?;
        let own = self.engine()?;
        let engine = match lenses_on(&own, &host.profile.id, transport.as_ref()) {
            Ok(engine) => engine,
            Err(_) => own.at(&host.profile.id, &own.config().home)?,
        };
        let report =
            transport.scan_disk(path, options, Arc::default(), &mut |_, _, _| {}, &|_| {})?;
        let tree = &report.tree;
        let root = tree
            .nodes
            .get(tree.root as usize)
            .context("invalid scan root")?;
        let audit = engine.audit_disk(tree);
        let capture = HostSnapshot::capture(
            host.profile.id.clone(),
            &host.profile.label,
            "hub scan",
            CaptureData {
                disk: Some(tree),
                telemetry: None,
                telemetry_history: vec![],
            },
            SnapshotScope::only(heft_core::Resource::Disk),
            60_000,
        );
        let meta = SnapshotStore::at(&self.snapshot_dir)?.save(&capture)?;
        self.store.record_scan_summary(&ScanSummary {
            host_id: id.into(),
            snapshot_id: meta.id,
            ts_ms: meta.created_at_ms,
            root_path: tree.root_path.clone(),
            total_bytes: root.logical_size,
            allocated_bytes: root.allocated_size,
            entry_count: tree.nodes.len() as u64,
            unclassified_bytes: audit.total_bytes.saturating_sub(audit.any_marked_bytes),
            lens_totals_json: serde_json::to_value(audit.dimensions)?,
        })?;
        Ok(report)
    }

    pub fn tick(&mut self, now_ms: i64) -> TickSummary {
        let mut out = TickSummary::default();
        if now_ms >= self.maintenance_ms {
            match self.store.rollup_and_prune(now_ms) {
                Ok(()) => self.maintenance_ms = now_ms.saturating_add(HOUR),
                Err(e) => out.errors.push(format!("maintenance: {e}")),
            }
        }
        for host in &mut self.hosts {
            if now_ms < host.next_ms {
                continue;
            }
            out.polled += 1;
            let sample = match host.poll(self.detail) {
                Ok(report) => {
                    let snapshot = &host.cached.insert(report).snapshot;
                    host.failures = 0;
                    host.error = None;
                    let hub_clock_ms = now_ms;
                    Some(Sample {
                        ts_ms: hub_clock_ms,
                        ..Sample::from(snapshot)
                    })
                }
                Err(e) => {
                    host.failures = host.failures.saturating_add(1);
                    host.error = Some(e.to_string());
                    out.failed += 1;
                    out.errors.push(format!("{}: {e}", host.id()));
                    None
                }
            };
            let delay = self
                .config
                .poll_interval_ms
                .max(1)
                .saturating_mul(1 << host.failures.min(6));
            host.next_ms = now_ms.saturating_add(delay);
            let id = host.id();
            let result = (|| -> Result<()> {
                let (baseline, history) = if let Some(s) = &sample {
                    self.store.record_telemetry(id, s)?;
                    out.recorded += 1;
                    (
                        self.store.baseline_between(
                            id,
                            now_ms.saturating_sub(self.config.baseline_window_ms),
                            now_ms,
                        )?,
                        self.store
                            .query_history(id, now_ms.saturating_sub(self.config.lookback_ms))?,
                    )
                } else {
                    (None, History::default())
                };
                let prev = self.store.load_alert_state(id)?;
                let (events, states) = evaluate_short_term_drift(
                    id,
                    now_ms,
                    Observations {
                        latest: sample.as_ref(),
                        baseline: baseline.as_ref(),
                        prev_hour_sample: history.raw.first(),
                        consecutive_failures: host.failures,
                    },
                    &self.config,
                    &prev,
                );
                for event in events {
                    for sink in &self.sinks {
                        if let Err(e) = sink.send(&event) {
                            out.errors.push(format!("{id} alert: {e}"))
                        }
                    }
                    out.alerts.push(event);
                }
                self.store.save_alert_state(&states)
            })();
            if let Err(e) = result {
                out.errors.push(format!("{id}: {e}"))
            }
        }
        out
    }
    fn selected<'a>(&'a self, id: Option<&'a str>) -> impl Iterator<Item = &'a Host> {
        self.hosts
            .iter()
            .filter(move |h| id.is_none_or(|id| id == h.id()))
    }
    pub fn query_status(
        &self,
        host_id: Option<&str>,
        live: bool,
        detail: TelemetryDetail,
    ) -> Result<Vec<HostStatus>> {
        self.selected(host_id)
            .map(|h| {
                let (live_report, error) = if live {
                    match h.poll(detail) {
                        Ok(s) => (Some(s), None),
                        Err(e) => (None, Some(e.to_string())),
                    }
                } else {
                    (None, h.error.clone())
                };
                let used_agent = live_report
                    .as_ref()
                    .or(h.cached.as_ref())
                    .is_some_and(|r| r.used_agent);
                let live_snapshot = live_report.map(|r| r.snapshot);
                let cached_snapshot = h.cached.as_ref().filter(|_| !live).map(|r| {
                    let mut snapshot = r.snapshot.clone();
                    if detail == TelemetryDetail::Summary {
                        snapshot.processes.clear();
                    }
                    snapshot
                });
                let latest = match &live_snapshot {
                    Some(s) => Some(Sample::from(s)),
                    None => self.store.latest(h.id())?,
                };
                Ok(HostStatus {
                    profile: h.profile.clone(),
                    latest,
                    live_snapshot,
                    cached_snapshot,
                    used_agent,
                    baseline: self
                        .store
                        .compute_baseline(h.id(), self.config.baseline_window_ms)?,
                    consecutive_failures: h.failures,
                    error,
                })
            })
            .collect()
    }
    pub fn query_history(&self, host_id: &str, since_ms: i64) -> Result<History> {
        self.store.query_history(host_id, since_ms)
    }
    pub fn query_drift(&self, host_id: Option<&str>, now_ms: i64, days: u32) -> Vec<DriftReport> {
        self.selected(host_id)
            .map(|h| {
                compute_long_term_drift(&self.store, h.id(), now_ms, days).unwrap_or_else(|e| {
                    DriftReport {
                        host_id: h.id().into(),
                        days,
                        error: Some(e.to_string()),
                        ..Default::default()
                    }
                })
            })
            .collect()
    }
    fn lenses(&self) -> Result<LensConfig> {
        let home = dirs::home_dir().context("missing home directory")?;
        if self.lens_path.try_exists()? {
            load_or_create_config(&self.lens_path, &home.to_string_lossy())
        } else {
            Ok(starter_config(home.to_string_lossy()))
        }
    }
    pub fn engine(&self) -> Result<LensEngine> {
        LensEngine::new(self.lenses()?)
    }

    pub fn tag_path(
        &mut self,
        dim: &str,
        path: &str,
        value: &str,
        apply: bool,
    ) -> Result<LensConfig> {
        self.set_tag(dim, path, Some(value), None, apply)
    }
    pub fn set_tag(
        &mut self,
        dim: &str,
        path: &str,
        value: Option<&str>,
        only_on: Option<&HostId>,
        apply: bool,
    ) -> Result<LensConfig> {
        check_literal_path(path)?;
        ensure!(
            value.is_none_or(|v| !v.trim().is_empty()),
            "empty path or mark"
        );
        let host = only_on.map(|id| self.named_host(id)).transpose()?;
        self.edit_lenses(apply, |config| {
            let home = config.home.clone();
            let (place, scope) = place_on(host.as_ref(), path, &home);
            let def = config.dimension_mut(dim)?;
            ensure!(def.derive.is_none(), "cannot mark a derived dimension");
            match value {
                Some(value) => def.set_place(&place, scope, value),
                None => def.clear_place(&place, scope),
            }
            Ok(())
        })
    }
    pub fn set_note(
        &mut self,
        dim: &str,
        path: &str,
        note: Option<&str>,
        only_on: Option<&HostId>,
        apply: bool,
    ) -> Result<LensConfig> {
        let host = only_on.map(|id| self.named_host(id)).transpose()?;
        self.edit_lenses(apply, |config| {
            let home = config.home.clone();
            let (place, scope) = place_on(host.as_ref(), path, &home);
            config.set_note_on(dim, &place, scope, note)
        })
    }
    fn named_host(&self, id: &HostId) -> Result<NamedHost> {
        if id == &HostId::LOCAL {
            return Ok(NamedHost {
                id: HostId::LOCAL,
                home: None,
            });
        }
        let mut hosts = self.hosts.iter();
        let host = hosts.find(|host| host.profile.id.name() == id.name());
        let host = host.with_context(|| format!("unknown host {id}"))?;
        let transport = host.transport.as_ref().context("missing host transport")?;
        Ok(NamedHost {
            id: host.profile.id.clone(),
            home: Some(home_of(transport.as_ref())?),
        })
    }
    fn edit_lenses(
        &mut self,
        apply: bool,
        edit: impl FnOnce(&mut LensConfig) -> Result<()>,
    ) -> Result<LensConfig> {
        let original = match std::fs::read(&self.lens_path) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err.into()),
        };
        let mut config = match &original {
            Some(bytes) => LensEngine::from_yaml(bytes)?.into_config(),
            None => starter_config(
                dirs::home_dir()
                    .context("missing home directory")?
                    .to_string_lossy(),
            ),
        };
        edit(&mut config)?;
        let engine = LensEngine::new(config)?;
        if apply {
            heft_lenses::save_if_unchanged(&self.lens_path, engine.config(), original.as_deref())?;
        }
        Ok(engine.into_config())
    }
    pub fn query_lenses(&self, host_id: &str) -> Result<HostLenses> {
        Ok(HostLenses {
            config: self.lenses()?,
            latest_scan: self.store.query_scan_summaries(host_id, 1)?.pop(),
        })
    }
    pub fn list_snapshots(&self, host_id: Option<&str>) -> Result<Vec<SnapshotMeta>> {
        let mut snapshots = SnapshotStore::at(&self.snapshot_dir)?.list(None)?;
        if let Some(id) = host_id {
            snapshots.retain(|m| m.host_id.as_str() == id);
        }
        Ok(snapshots)
    }
}

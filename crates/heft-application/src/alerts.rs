use crate::store::{DAY, HOUR, Sample, StateStore};
use heft_core::HostId;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Write, sync::Mutex, time::Duration};
const GIB: f64 = 1073741824.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertConfig {
    pub poll_interval_ms: i64,
    pub cooldown_ms: i64,
    pub disk_free_pct: f64,
    pub disk_free_gib: f64,
    pub jump_gib: f64,
    pub lookback_ms: i64,
    pub baseline_window_ms: i64,
    pub min_samples: u64,
    pub cpu_margin_pct: f64,
    pub mem_margin_gib: f64,
    pub swap_margin_gib: f64,
    pub failure_threshold: u32,
}
impl Default for AlertConfig {
    fn default() -> Self {
        Self {
            poll_interval_ms: 60_000,
            cooldown_ms: 6 * HOUR,
            disk_free_pct: 10.,
            disk_free_gib: 10.,
            jump_gib: 5.,
            lookback_ms: HOUR,
            baseline_window_ms: 7 * DAY,
            min_samples: 12,
            cpu_margin_pct: 30.,
            mem_margin_gib: 2.,
            swap_margin_gib: 1.,
            failure_threshold: 3,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlertKind {
    DiskLowFree,
    DiskSuddenJump,
    ResourceBaselineSpike,
    HostUnreachable,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlertEvent {
    pub host_id: HostId,
    pub ts_ms: i64,
    pub kind: AlertKind,
    pub detail: serde_json::Value,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct HostBaseline {
    pub sample_count: u64,
    pub cpu_avg: f64,
    pub cpu_max: f64,
    pub mem_avg_bytes: f64,
    pub mem_max_bytes: u64,
    pub swap_max_bytes: u64,
    pub root_used_max_bytes: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlertStateEntry {
    pub rule_key: String,
    pub host_id: HostId,
    pub active: bool,
    pub last_fired_ms: Option<i64>,
    pub last_value: f64,
    pub detail_json: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Observations<'a> {
    pub latest: Option<&'a Sample>,
    pub baseline: Option<&'a HostBaseline>,
    pub prev_hour_sample: Option<&'a Sample>,
    pub consecutive_failures: u32,
}

pub fn evaluate_short_term_drift(
    host_id: &str,
    now_ms: i64,
    observed: Observations<'_>,
    config: &AlertConfig,
    prev_states: &[AlertStateEntry],
) -> (Vec<AlertEvent>, Vec<AlertStateEntry>) {
    let Observations {
        latest,
        baseline,
        prev_hour_sample,
        consecutive_failures,
    } = observed;
    let mut events = Vec::new();
    let mut states: Vec<_> = prev_states
        .iter()
        .filter(|s| s.host_id.as_str() == host_id)
        .cloned()
        .collect();
    let mut check = |kind: AlertKind, active: bool, value: f64, detail: serde_json::Value| {
        let key = format!("{kind:?}");
        let state = match states.iter().position(|s| s.rule_key == key) {
            Some(i) => &mut states[i],
            None => {
                states.push(AlertStateEntry {
                    rule_key: key,
                    host_id: host_id.into(),
                    active: false,
                    last_fired_ms: None,
                    last_value: value,
                    detail_json: String::new(),
                });
                states.last_mut().unwrap()
            }
        };
        if active
            && (!state.active
                || state
                    .last_fired_ms
                    .is_none_or(|t| now_ms.saturating_sub(t) >= config.cooldown_ms))
        {
            events.push(AlertEvent {
                host_id: host_id.into(),
                ts_ms: now_ms,
                kind,
                detail: detail.clone(),
            });
            state.last_fired_ms = Some(now_ms);
        }
        state.active = active;
        state.last_value = value;
        state.detail_json = detail.to_string();
    };
    check(
        AlertKind::HostUnreachable,
        consecutive_failures >= config.failure_threshold.max(1),
        consecutive_failures.into(),
        serde_json::json!({"failures":consecutive_failures}),
    );
    if let Some(s) = latest {
        if let (Some(free), Some(total)) =
            (s.root_free_bytes, s.root_total_bytes.filter(|t| *t > 0))
        {
            let pct = 100. * free as f64 / total as f64;
            let gib = free as f64 / GIB;
            check(
                AlertKind::DiskLowFree,
                pct < config.disk_free_pct || gib < config.disk_free_gib,
                pct,
                serde_json::json!({"free_pct":pct,"free_gib":gib}),
            );
            if let Some(old) = prev_hour_sample
                .filter(|p| {
                    p.ts_ms < now_ms
                        && now_ms.saturating_sub(p.ts_ms) <= config.lookback_ms
                        && p.root_total_bytes == Some(total)
                })
                .and_then(Sample::used)
            {
                let delta = (total.saturating_sub(free) as f64 - old as f64) / GIB;
                check(
                    AlertKind::DiskSuddenJump,
                    delta > config.jump_gib,
                    delta,
                    serde_json::json!({"growth_gib":delta}),
                );
            }
        }
        if let Some(b) = baseline.filter(|b| b.sample_count >= config.min_samples) {
            let cpu = s.cpu_pct - b.cpu_avg;
            let mem = (s.mem_used_bytes as f64 - b.mem_avg_bytes) / GIB;
            let swap = (s.swap_used_bytes as f64 - b.swap_max_bytes as f64) / GIB;
            let spike = cpu > config.cpu_margin_pct
                || mem > config.mem_margin_gib
                || swap > config.swap_margin_gib;
            check(
                AlertKind::ResourceBaselineSpike,
                spike,
                s.cpu_pct,
                serde_json::json!({"cpu_delta_pct":cpu,"mem_delta_gib":mem,"swap_above_peak_gib":swap}),
            );
        }
    }
    (events, states)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DriftReport {
    pub host_id: HostId,
    pub days: u32,
    pub earlier: Option<HostBaseline>,
    pub recent: Option<HostBaseline>,
    pub disk_growth_bytes: Option<i64>,
    pub disk_bytes_per_day: Option<f64>,
    pub cpu_shift_pct: Option<f64>,
    pub mem_shift_bytes: Option<f64>,
    pub unclassified_growth_bytes: Option<i64>,
    pub error: Option<String>,
}
pub fn compute_long_term_drift(
    store: &StateStore,
    host_id: &str,
    now_ms: i64,
    days: u32,
) -> anyhow::Result<DriftReport> {
    anyhow::ensure!(days > 0, "days must be positive");
    let span = i64::from(days) * DAY;
    let split = now_ms.saturating_sub(span);
    let start = split.saturating_sub(span);
    let earlier = store.baseline_between(host_id, start, split)?;
    let recent = store.baseline_between(host_id, split, now_ms.saturating_add(1))?;
    let scans = store.scan_pair(host_id, start, split, now_ms)?;
    Ok(compare_windows(host_id, days, earlier, recent, scans))
}

fn compare_windows(
    host_id: &str,
    days: u32,
    earlier: Option<HostBaseline>,
    recent: Option<HostBaseline>,
    scans: Option<(i64, i64)>,
) -> DriftReport {
    let unclassified_growth_bytes = scans.map(|(a, b)| b - a);
    let mut report = DriftReport {
        host_id: host_id.into(),
        days,
        earlier,
        recent,
        unclassified_growth_bytes,
        ..Default::default()
    };
    if let (Some(a), Some(b)) = (&report.earlier, &report.recent) {
        report.cpu_shift_pct = Some(b.cpu_avg - a.cpu_avg);
        report.mem_shift_bytes = Some(b.mem_avg_bytes - a.mem_avg_bytes);
        if let (Some(old), Some(new)) = (a.root_used_max_bytes, b.root_used_max_bytes) {
            let growth = new as i64 - old as i64;
            report.disk_growth_bytes = Some(growth);
            report.disk_bytes_per_day = Some(growth as f64 / f64::from(days));
        }
    }
    report
}

pub trait AlertSink: Send + Sync {
    fn send(&self, event: &AlertEvent) -> Result<(), String>;
}
pub struct StdoutSink;
impl AlertSink for StdoutSink {
    fn send(&self, event: &AlertEvent) -> Result<(), String> {
        let line = serde_json::to_string(event).map_err(|e| e.to_string())?;
        writeln!(std::io::stdout().lock(), "{line}").map_err(|e| e.to_string())
    }
}
#[derive(Default)]
pub struct RecordingSink(Mutex<Vec<AlertEvent>>);
impl RecordingSink {
    pub fn events(&self) -> Vec<AlertEvent> {
        self.0.lock().unwrap().clone()
    }
}
impl AlertSink for RecordingSink {
    fn send(&self, event: &AlertEvent) -> Result<(), String> {
        self.0.lock().unwrap().push(event.clone());
        Ok(())
    }
}
pub struct WebhookSink {
    url: String,
    headers: BTreeMap<String, String>,
    agent: ureq::Agent,
}
impl WebhookSink {
    pub fn new(url: String, bearer: Option<String>, mut headers: BTreeMap<String, String>) -> Self {
        if let Some(token) = bearer {
            headers.insert("Authorization".into(), format!("Bearer {token}"));
        }
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .max_redirects(0)
            .build()
            .into();
        Self {
            url,
            headers,
            agent,
        }
    }
}
impl AlertSink for WebhookSink {
    fn send(&self, event: &AlertEvent) -> Result<(), String> {
        let mut req = self.agent.post(&self.url);
        for (k, v) in &self.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let res = req.send_json(event).map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("webhook returned {}", res.status()));
        }
        Ok(())
    }
}

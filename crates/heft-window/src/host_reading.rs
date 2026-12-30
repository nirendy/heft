use crate::settings::AppSettings;
use crate::state::HostRuntimeState;
use egui::Color32;
use heft_application::UsualHour;
use heft_core::format::format_bytes;
use heft_core::resources::{MinuteSample, TelemetryHistory, TelemetrySnapshot};
use heft_core::{Load, Resource};
use heft_ui::meters::Panel;
use heft_ui::readings::{DISK_FULL_PCT, disk_alert, low_battery};
use heft_ui::{Theme, tr};

const BUSY_CPU_PCT: f32 = 70.0;
const BUSY_MEMORY_PCT: f32 = 75.0;
const LEAST_MINUTES_OVER_LIMIT: usize = 2;
const LONGEST_PAUSE_MS: i64 = 3 * 60_000;

pub struct Reading {
    pub short: String,
    pub full: String,
    pub share: Option<f32>,
    pub alert: Option<Color32>,
    pub is_urgent: bool,
}

pub struct Overload {
    pub pct: f32,
    pub since_ms: Option<i64>,
}

impl Reading {
    fn new(short: String, full: String) -> Self {
        Self {
            short,
            full,
            share: None,
            alert: None,
            is_urgent: false,
        }
    }

    fn percent(pct: f32) -> Self {
        Self {
            share: Some(pct / 100.0),
            ..Self::new(format!("{pct:.0}"), format!(tr!(meter_pct_fmt), pct))
        }
    }

    fn limited(pct: f32, busy: f32, limit: f32, theme: &Theme) -> Self {
        let is_urgent = pct >= limit;
        let warning = (pct >= busy).then_some(theme.warn);
        Self {
            alert: if is_urgent {
                Some(theme.danger)
            } else {
                warning
            },
            is_urgent,
            ..Self::percent(pct)
        }
    }

    pub fn of(
        panel: Panel,
        host: &HostRuntimeState,
        disk_path: &str,
        limits: &AppSettings,
        theme: &Theme,
    ) -> Option<Self> {
        let latest = host.telemetry_history.latest();
        match panel {
            Panel::Of(Resource::Disk) => {
                let volume = latest.and_then(|sample| sample.volume_for_path(disk_path));
                let Some(volume) = volume else {
                    let scanned = host.scan.tree()?.total_bytes();
                    return Some(Self::new(short_bytes(scanned), format_bytes(scanned)));
                };
                let used = volume.used_pct();
                Some(Self {
                    alert: disk_alert(used, theme),
                    is_urgent: used >= DISK_FULL_PCT,
                    ..Self::percent(used)
                })
            }
            Panel::Of(Resource::Cpu) => {
                let (used, limit) = (latest?.cpu.total_pct, limits.cpu_alert_threshold_pct);
                Some(Self::limited(used, BUSY_CPU_PCT, limit, theme))
            }
            Panel::Of(Resource::Memory) => {
                let (used, limit) = (latest?.memory.used_pct(), limits.mem_alert_threshold_pct);
                Some(Self::limited(used, BUSY_MEMORY_PCT, limit, theme))
            }
            Panel::Of(Resource::Network) => {
                let rate = latest?.network?.per_sec();
                let full = Resource::Network.unit().format(rate);
                Some(Self::new(short_bytes(rate), full))
            }
            Panel::Gpu => {
                let hardware = &latest?.hardware;
                let asleep = || Self::new(tr!(meter_waiting).into(), tr!(no_readings).into());
                let used = hardware.gpu_pct.map(Self::percent);
                let reported = panel.is_reported_by(hardware);
                reported.then(|| used.unwrap_or_else(asleep))
            }
            Panel::Battery => {
                let hardware = &latest?.hardware;
                let is_low = low_battery(hardware, limits.battery_alert_threshold_pct);
                Some(Self {
                    alert: is_low.then_some(theme.warn),
                    is_urgent: is_low,
                    ..Self::percent(f32::from(hardware.battery_pct?))
                })
            }
        }
    }
}

fn short_bytes(bytes: u64) -> String {
    let mut amount = bytes as f64 / 1024.0;
    let mut unit = "K";
    for larger in ["M", "G", "T"] {
        if amount < 999.5 {
            break;
        }
        amount /= 1024.0;
        unit = larger;
    }
    if amount < 9.95 && unit != "K" {
        format!("{amount:.1}{unit}")
    } else {
        format!("{amount:.0}{unit}")
    }
}

pub fn pct_and_limit(resource: Resource, limits: &AppSettings) -> Option<(MinutePct, f32)> {
    match resource {
        Resource::Cpu => Some((|minute| minute.cpu, limits.cpu_alert_threshold_pct)),
        Resource::Memory => Some((|minute| minute.memory, limits.mem_alert_threshold_pct)),
        Resource::Disk | Resource::Network => None,
    }
}

pub type MinutePct = fn(&MinuteSample) -> f32;

pub fn overload(history: &TelemetryHistory, pct: MinutePct, limit: f32) -> Option<Overload> {
    let is_next_to = |minute: &MinuteSample, later: &MinuteSample| {
        later.timestamp_ms - minute.timestamp_ms <= LONGEST_PAUSE_MS
    };
    let is_over = |minute: &MinuteSample| pct(minute) >= limit;
    let mut minutes = history.minutes().rev().peekable();
    let unfinished = minutes.next()?;
    let newest = minutes.next_if(|minute| is_over(minute) && is_next_to(minute, unfinished))?;
    let (mut oldest, mut count) = (newest, 1);
    while let Some(minute) = minutes.next_if(|minute| is_over(minute) && is_next_to(minute, oldest))
    {
        (oldest, count) = (minute, count + 1);
    }
    let has_seen_start = minutes
        .next()
        .is_some_and(|before| is_next_to(before, oldest));
    (count >= LEAST_MINUTES_OVER_LIMIT).then(|| Overload {
        pct: pct(newest),
        since_ms: has_seen_start.then_some(oldest.timestamp_ms),
    })
}

pub fn usual_shares(
    resource: Resource,
    sample: &TelemetrySnapshot,
    usual: &UsualHour,
) -> Option<[f32; 2]> {
    let whole = match resource {
        Resource::Cpu => 10_000,
        Resource::Memory => sample.memory.total_bytes,
        Resource::Disk | Resource::Network => 0,
    };
    let share = |load: Load| load.of(resource) as f32 / whole as f32;
    (whole > 0).then(|| [share(usual.low), share(usual.high)])
}

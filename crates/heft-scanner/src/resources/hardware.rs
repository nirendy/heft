use heft_core::resources::{HardwareSnapshot, InterfaceActivity};
#[cfg(target_os = "macos")]
pub(super) use platform::disks;
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
#[path = "hardware/apple.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "hardware/linux.rs"]
mod platform;

#[derive(Default)]
pub(super) struct Hardware {
    #[cfg(target_os = "macos")]
    instruments: platform::Instruments,
    #[cfg(target_os = "macos")]
    accessories: platform::Accessories,
    cached: HardwareSnapshot,
    power_at: Option<Instant>,
    gpu_at: Option<Instant>,
}

impl Hardware {
    pub fn sample(&mut self) -> HardwareSnapshot {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let now = Instant::now();
            if self
                .power_at
                .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(10))
            {
                let mut fresh = HardwareSnapshot::default();
                platform::power(&mut fresh);
                fresh.gpu_pct = self.cached.gpu_pct;
                fresh.gpu_memory_bytes = self.cached.gpu_memory_bytes;
                #[cfg(target_os = "macos")]
                {
                    self.instruments.fans(&mut fresh);
                    fresh.efficiency_mhz = self.cached.efficiency_mhz;
                    fresh.performance_mhz = self.cached.performance_mhz;
                    fresh.bluetooth = std::mem::take(&mut self.cached.bluetooth);
                }
                fresh.clocks = world_clocks();
                self.cached = fresh;
                self.power_at = Some(now);
            }
            #[cfg(target_os = "macos")]
            self.accessories.refresh(&mut self.cached);
            if self
                .gpu_at
                .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1))
            {
                self.cached.gpu_pct = None;
                self.cached.gpu_memory_bytes = None;
                platform::gpu(&mut self.cached);
                #[cfg(target_os = "macos")]
                self.instruments.clocks(&mut self.cached);
                self.gpu_at = Some(now);
            }
        }
        self.cached.clone()
    }
}

fn percent(now: u64, max: u64) -> Option<u8> {
    (max > 0).then(|| (100.0 * now as f64 / max as f64).round().min(100.0) as u8)
}

pub(super) fn drops(interfaces: &mut [InterfaceActivity]) {
    #[cfg(target_os = "linux")]
    if let Ok(stats) = std::fs::read_to_string("/proc/net/dev") {
        for row in stats.lines() {
            let Some((name, fields)) = row.split_once(':') else {
                continue;
            };
            if let Some(item) = interfaces.iter_mut().find(|item| item.name == name.trim()) {
                let mut f = fields.split_whitespace();
                if let (Some(rx), Some(tx)) = (f.nth(3), f.nth(7)) {
                    item.dropped = rx
                        .parse::<u64>()
                        .ok()
                        .zip(tx.parse().ok())
                        .map(|(a, b)| a.saturating_add(b));
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = interfaces;
}

fn world_clocks() -> Vec<(String, String)> {
    let zones = std::env::var("HEFT_TIME_ZONES")
        .unwrap_or_else(|_| "UTC,America/New_York,Europe/London,Asia/Tokyo".into());
    let now = jiff::Timestamp::now();
    zones
        .split(',')
        .map(str::trim)
        .take(16)
        .filter_map(|zone| {
            let time = now.in_tz(zone).ok()?;
            Some((zone.to_owned(), time.strftime("%a %H:%M %Z").to_string()))
        })
        .collect()
}

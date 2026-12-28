use heft_core::resources::{DiskActivity, ResourceDetails};
use std::collections::HashMap;
use std::time::Instant;

#[cfg(target_os = "macos")]
#[path = "darwin.rs"]
mod platform;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;

#[derive(Default)]
pub(super) struct Activity {
    pub temperatures: super::temperatures::Temperatures,
    ticks: Option<[u64; 3]>,
    disks: Option<(Instant, [u64; 2])>,
    pub process_disk: ProcessRates,
    pub process_cpu: ProcessRates,
}

#[derive(Default)]
pub(super) struct ProcessRates {
    amounts: HashMap<(u32, u64), u64>,
    read: Option<Instant>,
}

fn rate(before: u64, after: u64, seconds: f64) -> u64 {
    (after.saturating_sub(before) as f64 / seconds.max(0.001)) as u64
}

impl Activity {
    pub fn read(&mut self, cpus: &[sysinfo::Cpu]) -> ResourceDetails {
        let mut details = ResourceDetails {
            uptime_secs: sysinfo::System::uptime().ok(),
            ..Default::default()
        };
        self.temperatures.read(&mut details);
        if cfg!(target_os = "linux") && !cpus.is_empty() {
            let mhz = cpus.iter().map(sysinfo::Cpu::frequency).sum::<u64>() / cpus.len() as u64;
            details.frequency_mhz = (mhz > 0).then_some(mhz);
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let (cpu, disk) = platform::sample(&mut details);
            self.update(&mut details, cpu, disk, Instant::now());
        }
        details
    }

    fn update(
        &mut self,
        out: &mut ResourceDetails,
        cpu: Option<[u64; 3]>,
        disk: Option<[u64; 2]>,
        now: Instant,
    ) {
        if let (Some(prev), Some(next)) = (self.ticks, cpu) {
            let delta: [u64; 3] = std::array::from_fn(|i| next[i].saturating_sub(prev[i]));
            let total = delta.iter().sum::<u64>();
            if total > 0 {
                out.user_pct = Some(100.0 * delta[0] as f32 / total as f32);
                out.system_pct = Some(100.0 * delta[1] as f32 / total as f32);
            }
        }
        self.ticks = cpu;
        if let (Some((at, [r, w])), Some([read_bytes, written_bytes])) = (self.disks, disk) {
            let elapsed = now.duration_since(at).as_secs_f64();
            out.disk = Some(DiskActivity {
                read_bytes,
                written_bytes,
                read_per_sec: rate(r, read_bytes, elapsed),
                written_per_sec: rate(w, written_bytes, elapsed),
            });
        }
        self.disks = disk.map(|d| (now, d));
    }
}

impl ProcessRates {
    pub fn per_second(&mut self) -> impl FnMut(u32, u64, u64) -> Option<u64> + '_ {
        let now = Instant::now();
        let elapsed = self
            .read
            .replace(now)
            .map(|read| now.duration_since(read).as_secs_f64());
        let previous = std::mem::take(&mut self.amounts);
        move |pid, start, amount| {
            let key = (pid, start);
            self.amounts.insert(key, amount);
            Some(rate(*previous.get(&key)?, amount, elapsed?))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_sample_is_a_baseline_and_resets_do_not_spike() {
        let mut activity = Activity::default();
        let now = Instant::now();
        let mut out = ResourceDetails::default();
        activity.update(&mut out, Some([10, 20, 30]), Some([100, 200]), now);
        assert!(out.disk.is_none() && out.user_pct.is_none());
        activity.update(
            &mut out,
            Some([11, 22, 31]),
            Some([200, 10]),
            now + std::time::Duration::from_secs(2),
        );
        assert_eq!(out.user_pct, Some(25.0));
        assert_eq!(out.system_pct, Some(50.0));
        let disk = out.disk.unwrap();
        assert_eq!((disk.read_per_sec, disk.written_per_sec), (50, 0));
    }
    #[test]
    fn a_reused_pid_does_not_inherit_io() {
        let mut rates = ProcessRates::default();
        assert_eq!(rates.per_second()(1, 100, 1000), None);
        assert_eq!(rates.per_second()(1, 200, 2000), None);
        assert_eq!(rates.per_second()(1, 200, 2000), Some(0));
    }
}

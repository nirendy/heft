use crate::{HostId, Resource};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::ops::RangeInclusive;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryPressure {
    Normal,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HostInfo {
    pub id: HostId,
    pub label: String,
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub cpu_brand: String,
    pub core_count: usize,
    pub total_memory: u64,
    pub boot_id: Option<String>,
    pub is_remote: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CpuSnapshot {
    pub total_pct: f32,
    pub per_core_pct: Vec<f32>,
    pub load_avg: [f64; 3],
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemorySnapshot {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub pressure: Option<MemoryPressure>,
}

impl MemorySnapshot {
    pub fn used_pct(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes as f64 / self.total_bytes as f64 * 100.0) as f32
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct NetworkSnapshot {
    pub received_per_sec: u64,
    pub sent_per_sec: u64,
    pub received_bytes: u64,
    pub sent_bytes: u64,
}

impl NetworkSnapshot {
    pub fn per_sec(&self) -> u64 {
        self.received_per_sec + self.sent_per_sec
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessTraffic {
    pub received_per_sec: u64,
    pub sent_per_sec: u64,
}

impl ProcessTraffic {
    pub fn per_sec(self) -> u64 {
        self.received_per_sec + self.sent_per_sec
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskVolumeInfo {
    pub name: String,
    pub mount_point: String,
    pub fs_type: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
}

impl DiskVolumeInfo {
    pub fn occupied_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.available_bytes)
    }

    pub fn used_pct(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes as f64 / self.total_bytes as f64 * 100.0) as f32
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProcessInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_bytes_per_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<std::num::NonZeroU64>,
    pub pid: u32,
    pub ppid: Option<u32>,
    pub name: String,
    pub exe: Option<Arc<str>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serves_app: Option<Arc<str>>,
    pub cwd: Option<Arc<str>>,
    pub cpu_pct: f32,
    pub rss_bytes: u64,
    pub footprint_bytes: Option<u64>,
    pub status: String,
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<ProcessTraffic>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct ProcessId {
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<std::num::NonZeroU64>,
}

impl ProcessInfo {
    pub fn identity(&self) -> ProcessId {
        ProcessId {
            pid: self.pid,
            start_time: self.start_time,
        }
    }

    pub fn effective_memory_bytes(&self) -> u64 {
        self.footprint_bytes.unwrap_or(self.rss_bytes)
    }

    pub fn app_name(&self) -> &str {
        self.exe
            .as_deref()
            .and_then(app_holding)
            .or(self.serves_app.as_deref())
            .unwrap_or(&self.name)
    }
}

pub fn heaviest_apps(
    processes: &[ProcessInfo],
    resource: Resource,
    most: usize,
) -> Vec<(&str, u64)> {
    let mut totals: HashMap<&str, u64> = HashMap::new();
    for process in processes {
        *totals.entry(process.app_name()).or_default() += match resource {
            Resource::Disk => process.disk_bytes_per_sec.unwrap_or(0),
            _ => resource.used_by(process),
        };
    }
    let mut apps: Vec<_> = totals.into_iter().filter(|(_, used)| *used > 0).collect();
    apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    apps.truncate(most);
    apps
}

pub fn app_holding(path: &str) -> Option<&str> {
    path.split('/').find_map(|part| part.strip_suffix(".app"))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryDetail {
    Summary,
    #[default]
    Full,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskActivity {
    pub read_per_sec: u64,
    pub written_per_sec: u64,
    pub read_bytes: u64,
    pub written_bytes: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResourceDetails {
    pub memory_free_pct: Option<u8>,
    pub chip_celsius: Option<f32>,
    pub storage_celsius: Option<f32>,
    pub battery_celsius: Option<f32>,
    pub uptime_secs: Option<u64>,
    pub user_pct: Option<f32>,
    pub system_pct: Option<f32>,
    pub efficiency_cores: Option<usize>,
    pub frequency_mhz: Option<u64>,
    pub wired_bytes: Option<u64>,
    pub compressed_bytes: Option<u64>,
    pub disk: Option<DiskActivity>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HardwareSnapshot {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bluetooth: Vec<(String, u8)>,
    pub efficiency_mhz: Option<u64>,
    pub performance_mhz: Option<u64>,
    pub gpu_pct: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gpus: Vec<Gpu>,
    pub battery_pct: Option<u8>,
    pub charging: Option<bool>,
    pub plugged_in: Option<bool>,
    pub cycles: Option<u32>,
    pub battery_watts: Option<f32>,
    pub battery_health_pct: Option<u8>,
    pub fan_rpm: Option<u32>,
    pub processes: Option<usize>,
    pub interfaces: Vec<InterfaceActivity>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gpu {
    pub name: String,
    pub state: GpuState,
    pub usage_pct: Option<f32>,
    pub memory_used: Option<u64>,
    pub memory_total: Option<u64>,
    pub celsius: Option<f32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuState {
    #[default]
    Awake,
    Asleep,
    NotResponding,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InterfaceActivity {
    pub name: String,
    pub received_per_sec: u64,
    pub sent_per_sec: u64,
    pub errors: u64,
    pub dropped: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    #[serde(default)]
    pub hardware: HardwareSnapshot,
    #[serde(default)]
    pub details: ResourceDetails,
    pub timestamp_ms: i64,
    pub host: HostInfo,
    pub cpu: CpuSnapshot,
    pub memory: MemorySnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkSnapshot>,
    pub volumes: Vec<DiskVolumeInfo>,
    pub processes: Vec<ProcessInfo>,
}

impl TelemetrySnapshot {
    pub fn volume_for_path(&self, path: &str) -> Option<&DiskVolumeInfo> {
        let path = std::path::Path::new(path);
        if !path.is_absolute()
            || path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
        {
            return None;
        }
        self.volumes
            .iter()
            .filter(|volume| {
                let mount = std::path::Path::new(&volume.mount_point);
                mount.is_absolute() && path.starts_with(mount)
            })
            .max_by_key(|volume| {
                std::path::Path::new(&volume.mount_point)
                    .components()
                    .count()
            })
    }

    pub fn distinct_volumes(&self, main_path: &str) -> Vec<&DiskVolumeInfo> {
        let mut distinct: Vec<&DiskVolumeInfo> = Vec::new();
        for volume in self
            .volume_for_path(main_path)
            .into_iter()
            .chain(&self.volumes)
        {
            let same = |seen: &&DiskVolumeInfo| {
                seen.name == volume.name && seen.total_bytes == volume.total_bytes
            };
            if !distinct.iter().any(same) {
                distinct.push(volume);
            }
        }
        distinct
    }
}

#[derive(Debug, Clone, Default)]
pub struct MinuteSample {
    pub timestamp_ms: i64,
    pub cpu: f32,
    pub memory: f32,
    pub gpu: Option<f32>,
    pub read: Option<f32>,
    pub written: Option<f32>,
    pub received: Option<f32>,
    pub sent: Option<f32>,
    pub battery: Option<f32>,
    counts: [u32; 8],
}

impl MinuteSample {
    fn record(&mut self, s: &TelemetrySnapshot) {
        self.timestamp_ms = s.timestamp_ms;
        let mut counts = self.counts.iter_mut();
        let mut update = |prior: Option<f32>, value: Option<f32>| {
            let n = counts.next()?;
            let Some(v) = value.filter(|v| v.is_finite()) else {
                return prior;
            };
            *n += 1;
            let old = prior.unwrap_or_default();
            Some(old + (v - old) / *n as f32)
        };
        self.cpu = update(Some(self.cpu), Some(s.cpu.total_pct)).unwrap_or_default();
        self.memory = update(Some(self.memory), Some(s.memory.used_pct())).unwrap_or_default();
        self.gpu = update(self.gpu, s.hardware.gpu_pct);
        let (disk, network) = (s.details.disk, s.network);
        self.read = update(self.read, disk.map(|d| d.read_per_sec as f32));
        self.written = update(self.written, disk.map(|d| d.written_per_sec as f32));
        self.received = update(self.received, network.map(|n| n.received_per_sec as f32));
        self.sent = update(self.sent, network.map(|n| n.sent_per_sec as f32));
        self.battery = update(self.battery, s.hardware.battery_pct.map(f32::from));
    }
}

#[derive(Debug, Clone)]
pub struct TelemetryHistory {
    minutes: VecDeque<MinuteSample>,
    capacity: usize,
    samples: VecDeque<TelemetrySnapshot>,
}

impl TelemetryHistory {
    pub fn new(capacity: usize) -> Self {
        Self {
            minutes: VecDeque::new(),
            capacity: capacity.max(1),
            samples: VecDeque::with_capacity(capacity.max(1)),
        }
    }

    pub fn push(&mut self, mut snapshot: TelemetrySnapshot) {
        if !snapshot.processes.is_empty()
            && let Some(previous) = self.samples.back()
        {
            let by_pid: HashMap<_, _> = previous.processes.iter().map(|p| (p.pid, p)).collect();
            for process in &mut snapshot.processes {
                let Some(prior) = by_pid.get(&process.pid) else {
                    continue;
                };
                if prior.exe == process.exe {
                    process.exe.clone_from(&prior.exe);
                }
                if prior.cwd == process.cwd {
                    process.cwd.clone_from(&prior.cwd);
                }
            }
        }
        let now = snapshot.timestamp_ms;
        if self
            .samples
            .back()
            .is_some_and(|last| last.host.id != snapshot.host.id || last.timestamp_ms > now)
        {
            self.clear();
        }
        while self
            .minutes
            .front()
            .is_some_and(|m| now.saturating_sub(m.timestamp_ms) >= 86_400_000)
        {
            self.minutes.pop_front();
        }
        if self
            .minutes
            .back()
            .is_none_or(|m| m.timestamp_ms.div_euclid(60_000) != now.div_euclid(60_000))
        {
            self.minutes.push_back(MinuteSample::default());
        }
        if let Some(current) = self.minutes.back_mut() {
            current.record(&snapshot);
        }
        if self.samples.len() >= self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(snapshot);
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn latest(&self) -> Option<&TelemetrySnapshot> {
        self.samples.back()
    }

    pub fn get(&self, index: usize) -> Option<&TelemetrySnapshot> {
        self.samples.get(index)
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &TelemetrySnapshot> {
        self.samples.iter()
    }

    pub fn average(&self, during: RangeInclusive<i64>) -> Option<TelemetrySnapshot> {
        let samples = || {
            let samples = self.samples.iter();
            samples.filter(|sample| during.contains(&sample.timestamp_ms))
        };
        let mut average = samples().next_back()?.clone();
        let count = samples().count() as u64;
        let mean =
            |amount: fn(&TelemetrySnapshot) -> u64| samples().map(amount).sum::<u64>() / count;
        let cpu = samples().map(|sample| sample.cpu.total_pct).sum::<f32>();
        average.cpu.total_pct = cpu / count as f32;
        average.memory.used_bytes = mean(|sample| sample.memory.used_bytes);
        average.memory.available_bytes = mean(|sample| sample.memory.available_bytes);
        if let Some(network) = &mut average.network {
            network.received_per_sec = mean(|s| s.network.unwrap_or_default().received_per_sec);
            network.sent_per_sec = mean(|s| s.network.unwrap_or_default().sent_per_sec);
        }
        average.processes = average_processes(samples());
        Some(average)
    }

    pub fn recent_processes(&self, oldest_ms: i64) -> &[ProcessInfo] {
        let newest = self.latest().map_or(0, |sample| sample.timestamp_ms);
        self.iter()
            .rev()
            .take_while(|sample| newest - sample.timestamp_ms <= oldest_ms)
            .find(|sample| !sample.processes.is_empty())
            .map_or(&[], |sample| &sample.processes)
    }

    pub fn minutes(&self) -> impl DoubleEndedIterator<Item = &MinuteSample> {
        self.minutes.iter()
    }

    pub fn clear(&mut self) {
        self.minutes.clear();
        self.samples.clear();
    }
}

fn average_processes<'a>(
    samples: impl DoubleEndedIterator<Item = &'a TelemetrySnapshot>,
) -> Vec<ProcessInfo> {
    #[derive(Default)]
    struct Sum<'a> {
        latest: Option<&'a ProcessInfo>,
        cpu_pct: f32,
        rss: u64,
        footprint: u64,
        received: u64,
        sent: u64,
        disk: u64,
    }
    let mut count = 0;
    let mut sums: HashMap<_, Sum<'a>> = HashMap::new();
    let newest_first = samples.rev().filter(|sample| !sample.processes.is_empty());
    for sample in newest_first {
        count += 1;
        for process in &sample.processes {
            let sum = sums.entry(process.identity()).or_default();
            sum.latest.get_or_insert(process);
            sum.cpu_pct += process.cpu_pct;
            sum.rss += process.rss_bytes;
            sum.footprint += process.footprint_bytes.unwrap_or_default();
            sum.disk += process.disk_bytes_per_sec.unwrap_or_default();
            let traffic = process.network.unwrap_or_default();
            sum.received += traffic.received_per_sec;
            sum.sent += traffic.sent_per_sec;
        }
    }
    let average = |sum: Sum<'_>| {
        let latest = sum.latest?;
        Some(ProcessInfo {
            cpu_pct: sum.cpu_pct / count as f32,
            rss_bytes: sum.rss / count,
            footprint_bytes: latest.footprint_bytes.map(|_| sum.footprint / count),
            disk_bytes_per_sec: latest.disk_bytes_per_sec.map(|_| sum.disk / count),
            network: latest.network.map(|_| ProcessTraffic {
                received_per_sec: sum.received / count,
                sent_per_sec: sum.sent / count,
            }),
            ..latest.clone()
        })
    };
    sums.into_values().filter_map(average).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_count_toward_their_app() {
        let process = |exe: &str, cpu_pct, memory| ProcessInfo {
            name: "helper".into(),
            exe: Some(exe.into()),
            cpu_pct,
            rss_bytes: memory,
            disk_bytes_per_sec: Some(memory),
            ..Default::default()
        };
        let processes = [
            process("/Applications/Maps.app/Contents/MacOS/Maps", 4.0, 10),
            process("/Applications/Maps.app/Contents/Helpers/helper", 5.0, 10),
            process("/usr/bin/helper", 8.0, 50),
        ];
        let heaviest = |resource, most| heaviest_apps(&processes, resource, most);
        assert_eq!(heaviest(Resource::Cpu, 5), [("Maps", 900), ("helper", 800)]);
        assert_eq!(heaviest(Resource::Memory, 1), [("helper", 50)]);
        assert_eq!(heaviest(Resource::Disk, 5)[1], ("Maps", 20));
    }

    #[test]
    fn a_disk_seen_through_two_mounts_is_listed_once() {
        let volume = |name: &str, mount_point: &str, available_bytes| DiskVolumeInfo {
            name: name.into(),
            mount_point: mount_point.into(),
            fs_type: String::new(),
            total_bytes: 100,
            available_bytes,
            used_bytes: 60,
        };
        let sample = TelemetrySnapshot {
            volumes: vec![
                volume("Backup", "/backup", 40),
                volume("System", "/", 40),
                volume("System", "/twin", 20),
            ],
            ..Default::default()
        };
        let distinct = sample.distinct_volumes("/home");
        let mounts: Vec<_> = distinct.iter().map(|v| v.mount_point.as_str()).collect();
        assert_eq!(mounts, ["/", "/backup"]);
    }

    #[test]
    fn history_shares_unchanged_paths_and_keeps_each_samples_values() {
        let mut history = TelemetryHistory::new(3);
        for timestamp_ms in 0..3 {
            let exe = if timestamp_ms == 2 { "/new" } else { "/app" };
            let process = ProcessInfo {
                pid: 10,
                exe: Some(exe.into()),
                cwd: Some("/dir".into()),
                cpu_pct: timestamp_ms as f32,
                ..Default::default()
            };
            history.push(TelemetrySnapshot {
                timestamp_ms,
                processes: vec![process],
                ..Default::default()
            });
        }
        let path = |i| history.get(i).unwrap().processes[0].exe.as_ref().unwrap();
        assert!(Arc::ptr_eq(path(0), path(1)));
        assert_eq!(path(2).as_ref(), "/new");
        assert_eq!(history.get(0).unwrap().processes[0].cpu_pct, 0.);
        assert_eq!(history.get(1).unwrap().processes[0].cpu_pct, 1.);
    }
}

use crate::HostId;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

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
    pub exe: Option<String>,
    pub cwd: Option<String>,
    pub cpu_pct: f32,
    pub rss_bytes: u64,
    pub footprint_bytes: Option<u64>,
    pub status: String,
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<ProcessTraffic>,
}

impl ProcessInfo {
    pub fn effective_memory_bytes(&self) -> u64 {
        self.footprint_bytes.unwrap_or(self.rss_bytes)
    }

    pub fn app_name(&self) -> &str {
        self.exe
            .as_deref()
            .and_then(|exe| exe.split('/').find_map(|part| part.strip_suffix(".app")))
            .unwrap_or(&self.name)
    }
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
    pub uptime_secs: Option<u64>,
    pub user_pct: Option<f32>,
    pub system_pct: Option<f32>,
    pub efficiency_cores: Option<usize>,
    pub frequency_mhz: Option<u64>,
    pub wired_bytes: Option<u64>,
    pub compressed_bytes: Option<u64>,
    pub disk: Option<DiskActivity>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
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
}

#[derive(Debug, Clone)]
pub struct TelemetryHistory {
    capacity: usize,
    samples: VecDeque<TelemetrySnapshot>,
}

impl TelemetryHistory {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            samples: VecDeque::with_capacity(capacity.max(1)),
        }
    }

    pub fn push(&mut self, snapshot: TelemetrySnapshot) {
        if let Some(last) = self.samples.back_mut()
            && last.host.id == snapshot.host.id
            && last.timestamp_ms == snapshot.timestamp_ms
        {
            let same_or_more_detail = snapshot.processes.len() >= last.processes.len();
            if same_or_more_detail {
                *last = snapshot;
            }
            return;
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

    pub fn iter(&self) -> impl Iterator<Item = &TelemetrySnapshot> {
        self.samples.iter()
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }
}

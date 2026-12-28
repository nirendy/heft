mod activity;
mod hardware;
#[cfg(target_os = "macos")]
mod protected;
#[cfg(target_os = "macos")]
mod responsible;
mod temperatures;
use crate::traffic::TrafficReader;
use chrono::Utc;
use heft_core::HostId;
use heft_core::resources::{
    CpuSnapshot, DiskVolumeInfo, HostInfo, MemoryPressure, MemorySnapshot, NetworkSnapshot,
    ProcessInfo, TelemetryDetail, TelemetrySnapshot,
};
use std::time::{Duration, Instant};
use sysinfo::{Disks, Networks, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

const VOLUME_REFRESH_INTERVAL: Duration = Duration::from_secs(20);

const DUPLICATE_TRAFFIC_INTERFACES: [&str; 11] = [
    "anpi", "ap", "awdl", "br-", "bridge", "docker", "llw", "nan", "veth", "virbr", "vmenet",
];

pub struct LocalTelemetryCollector {
    activity: activity::Activity,
    hardware: hardware::Hardware,
    sys: System,
    disks: Disks,
    disks_read: Instant,
    networks: Networks,
    networks_read: Instant,
    traffic: TrafficReader,
    #[cfg(target_os = "macos")]
    protected: protected::ProtectedProcesses,
    boot_id: Option<String>,
    os: String,
}

impl LocalTelemetryCollector {
    pub fn new() -> anyhow::Result<Self> {
        Self::for_detail(TelemetryDetail::Full)
    }

    pub fn for_detail(detail: TelemetryDetail) -> anyhow::Result<Self> {
        let mut activity = activity::Activity::default();
        let mut sys = System::new()?;
        sys.refresh_cpu_all();
        activity.read(sys.cpus());
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu(),
        );
        let networks = Networks::new_with_refreshed_list()?;
        let networks_read = Instant::now();
        let mut traffic = TrafficReader::default();
        if detail == TelemetryDetail::Full {
            traffic.read();
        }
        #[cfg(target_os = "macos")]
        let protected = {
            let mut protected = protected::ProtectedProcesses::default();
            if detail == TelemetryDetail::Full {
                protected.read_at_once();
            }
            protected
        };
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        let disks = Disks::new_with_refreshed_list()?;
        Ok(Self {
            activity,
            hardware: Default::default(),
            sys,
            disks,
            disks_read: Instant::now(),
            networks,
            networks_read,
            traffic,
            #[cfg(target_os = "macos")]
            protected,
            boot_id: read_boot_id(),
            os: System::long_os_version()?,
        })
    }

    pub fn collect(&mut self, host_id: &HostId, label: &str) -> anyhow::Result<TelemetrySnapshot> {
        self.collect_with_detail(host_id, label, TelemetryDetail::Full)
    }

    pub fn collect_with_detail(
        &mut self,
        host_id: &HostId,
        label: &str,
        detail: TelemetryDetail,
    ) -> anyhow::Result<TelemetrySnapshot> {
        self.sys.refresh_cpu_usage();
        #[cfg(target_os = "linux")]
        self.sys.refresh_cpu_frequency();
        let total_pct = self.sys.global_cpu_usage();
        self.sys.refresh_memory();
        if self.disks_read.elapsed() >= VOLUME_REFRESH_INTERVAL {
            self.disks.refresh(true);
            self.disks_read = Instant::now();
        }

        let cpus = self.sys.cpus();
        let per_core_pct: Vec<f32> = cpus.iter().map(|c| c.usage()).collect();
        let load = System::load_average()?;

        let host = HostInfo {
            id: host_id.clone(),
            label: label.to_string(),
            hostname: System::host_name()?,
            os: self.os.clone(),
            arch: std::env::consts::ARCH.to_string(),
            cpu_brand: cpus
                .first()
                .map(|c| c.brand().trim().to_string())
                .unwrap_or_else(|| "Unknown CPU".into()),
            core_count: cpus.len(),
            total_memory: self.sys.total_memory(),
            boot_id: self.boot_id.clone(),
            is_remote: false,
        };

        let memory = MemorySnapshot {
            total_bytes: self.sys.total_memory(),
            used_bytes: self.sys.used_memory(),
            available_bytes: self.sys.available_memory(),
            swap_total: self.sys.total_swap(),
            swap_used: self.sys.used_swap(),
            pressure: read_memory_pressure(),
        };

        let volumes: Vec<DiskVolumeInfo> = self
            .disks
            .iter()
            .filter(|d| d.total_space() > 0)
            .map(|d| {
                let total = d.total_space();
                let avail = d.available_space();
                DiskVolumeInfo {
                    name: {
                        let n = d.name().to_string_lossy().into_owned();
                        if n.is_empty() {
                            d.mount_point().to_string_lossy().into_owned()
                        } else {
                            n
                        }
                    },
                    mount_point: d.mount_point().to_string_lossy().into_owned(),
                    fs_type: d.file_system().to_string_lossy().into_owned(),
                    total_bytes: total,
                    available_bytes: avail,
                    used_bytes: total.saturating_sub(avail),
                }
            })
            .collect();

        let mut details = self.activity.read(cpus);
        let mut hardware = self.hardware.sample();
        if let (Some(e), Some(p), Some(n)) = (
            hardware.efficiency_mhz,
            hardware.performance_mhz,
            details.efficiency_cores,
        ) && n > 0
            && n < cpus.len()
        {
            details.frequency_mhz =
                Some((e * n as u64 + p * (cpus.len() - n) as u64) / cpus.len() as u64);
        }
        let network = self.read_network(&mut hardware);
        let processes = match detail {
            TelemetryDetail::Summary => Vec::new(),
            TelemetryDetail::Full => {
                let processes = self.collect_processes();
                hardware.processes = Some(processes.len());
                processes
            }
        };
        Ok(TelemetrySnapshot {
            hardware,
            details,
            timestamp_ms: Utc::now().timestamp_millis(),
            host,
            cpu: CpuSnapshot {
                total_pct,
                per_core_pct,
                load_avg: [load.one, load.five, load.fifteen],
            },
            memory,
            network: Some(network),
            volumes,
            processes,
        })
    }

    fn read_network(
        &mut self,
        hardware: &mut heft_core::resources::HardwareSnapshot,
    ) -> NetworkSnapshot {
        self.networks.refresh(true);
        let elapsed = self.networks_read.elapsed().as_secs_f64().max(0.001);
        self.networks_read = Instant::now();
        let mut network = NetworkSnapshot::default();
        let mut received = 0;
        let mut sent = 0;
        for (name, data) in self.networks.iter() {
            if data.mac_address().is_unspecified() || !carries_own_traffic(&name.to_string_lossy())
            {
                continue;
            }
            let name = name.to_string_lossy();
            hardware
                .interfaces
                .push(heft_core::resources::InterfaceActivity {
                    name: name.into_owned(),
                    received_per_sec: (data.received() as f64 / elapsed) as u64,
                    sent_per_sec: (data.transmitted() as f64 / elapsed) as u64,
                    errors: data
                        .total_errors_on_received()
                        .saturating_add(data.total_errors_on_transmitted()),
                    dropped: None,
                });
            received += data.received();
            sent += data.transmitted();
            network.received_bytes += data.total_received();
            network.sent_bytes += data.total_transmitted();
        }
        hardware.interfaces.sort_by(|a, b| a.name.cmp(&b.name));
        hardware::drops(&mut hardware.interfaces);
        network.received_per_sec = (received as f64 / elapsed) as u64;
        network.sent_per_sec = (sent as f64 / elapsed) as u64;
        network
    }

    fn collect_processes(&mut self) -> Vec<ProcessInfo> {
        self.traffic.read();
        #[cfg(target_os = "macos")]
        self.protected.read();
        let refresh = ProcessRefreshKind::nothing();
        #[cfg(target_os = "linux")]
        let refresh = refresh.with_disk_usage();
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            refresh
                .without_tasks()
                .with_cpu()
                .with_memory()
                .with_exe(UpdateKind::OnlyIfNotSet)
                .with_cwd(UpdateKind::Always)
                .with_user(UpdateKind::OnlyIfNotSet),
        );
        let mut disk_rate = self.activity.process_disk.per_second();
        let mut cpu_millis_rate = self.activity.process_cpu.per_second();
        let mut processes: Vec<ProcessInfo> = self
            .sys
            .processes()
            .iter()
            .map(|(pid, proc)| {
                let pid_u32 = pid.as_u32();
                let (footprint_bytes, io) = process_usage(pid_u32, proc);
                let cpu_millis = proc.accumulated_cpu_time();
                let cpu_rate = cpu_millis_rate(pid_u32, proc.start_time(), cpu_millis);
                ProcessInfo {
                    disk_bytes_per_sec: io
                        .and_then(|bytes| disk_rate(pid_u32, proc.start_time(), bytes)),
                    start_time: std::num::NonZeroU64::new(proc.start_time()),
                    pid: pid_u32,
                    ppid: proc.parent().map(|p| p.as_u32()),
                    name: proc.name().to_string_lossy().into_owned(),
                    exe: proc.exe().map(|p| p.to_string_lossy().as_ref().into()),
                    cwd: proc.cwd().map(|p| p.to_string_lossy().as_ref().into()),
                    cpu_pct: cpu_rate.map_or(proc.cpu_usage(), |millis| millis as f32 / 10.0),
                    rss_bytes: proc.memory(),
                    footprint_bytes,
                    status: format!("{:?}", proc.status()),
                    user: proc.user_id().map(|u| u.to_string()),
                    network: self.traffic.for_process(pid_u32, proc.start_time()),
                    serves_app: None,
                }
            })
            .collect();
        #[cfg(target_os = "macos")]
        for process in &mut processes {
            if process.footprint_bytes.is_none() {
                process.footprint_bytes = self.protected.memory_bytes(process.pid);
                process.cpu_pct = self.protected.cpu_pct(process.pid).unwrap_or(0.0);
            }
            process.serves_app = responsible::app_served_by(process, &self.sys);
        }

        processes.sort_by(|a, b| {
            b.cpu_pct
                .partial_cmp(&a.cpu_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.effective_memory_bytes().cmp(&a.effective_memory_bytes()))
        });

        processes
    }
}

fn carries_own_traffic(interface: &str) -> bool {
    !DUPLICATE_TRAFFIC_INTERFACES
        .iter()
        .any(|prefix| interface.starts_with(prefix))
}

#[cfg(target_os = "macos")]
fn process_usage(pid: u32, _proc: &sysinfo::Process) -> (Option<u64>, Option<u64>) {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::uninit();
    let rc = unsafe {
        libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V2, info.as_mut_ptr().cast())
    };
    if rc != 0 {
        return (None, None);
    }
    let info = unsafe { info.assume_init() };
    let footprint = info.ri_phys_footprint;
    (
        (footprint > 0).then_some(footprint),
        Some(
            info.ri_diskio_bytesread
                .saturating_add(info.ri_diskio_byteswritten),
        ),
    )
}

#[cfg(not(target_os = "macos"))]
fn process_usage(_pid: u32, proc: &sysinfo::Process) -> (Option<u64>, Option<u64>) {
    let io = proc.disk_usage();
    (
        None,
        cfg!(target_os = "linux")
            .then_some(io.total_read_bytes.saturating_add(io.total_written_bytes)),
    )
}

#[cfg(target_os = "macos")]
fn sysctl_bytes(name: &std::ffi::CStr) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 128];
    let mut len = buf.len();
    let rc = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

fn read_boot_id() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        sysctl_bytes(c"kern.bootsessionuuid").and_then(|b| {
            String::from_utf8(b)
                .ok()
                .map(|s| s.trim_end_matches('\0').to_string())
        })
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()
            .map(|s| s.trim().to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

fn read_memory_pressure() -> Option<MemoryPressure> {
    #[cfg(target_os = "macos")]
    {
        let bytes = sysctl_bytes(c"kern.memorystatus_vm_pressure_level")?;
        let raw: [u8; 4] = bytes.try_into().ok()?;
        match i32::from_ne_bytes(raw) {
            1 => Some(MemoryPressure::Normal),
            2 => Some(MemoryPressure::Warning),
            4 => Some(MemoryPressure::Critical),
            _ => None,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sample_reports_process_cpu() {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let busy = std::thread::scope(|scope| {
            scope.spawn(|| {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
            let sample = LocalTelemetryCollector::new()
                .and_then(|mut collector| collector.collect(&HostId::LOCAL, "Local"));
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            sample
        })
        .unwrap();
        let own = busy
            .processes
            .iter()
            .find(|p| p.pid == std::process::id())
            .unwrap();
        assert!(own.cpu_pct > 0.0);
        assert!(own.rss_bytes > 0);
        assert!(own.exe.is_some());
        assert!(own.cwd.is_some());
        assert!(own.user.is_some());
        assert!(!own.name.is_empty());
    }

    #[test]
    fn process_cpu_covers_the_whole_time_since_the_last_full_reading() {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let readings = std::thread::scope(|scope| {
            scope.spawn(|| {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
            let own_cpu = || -> anyhow::Result<f32> {
                let mut collector = LocalTelemetryCollector::new()?;
                collector.collect(&HostId::LOCAL, "Local")?;
                for _ in 0..4 {
                    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
                    let detail = TelemetryDetail::Summary;
                    collector.collect_with_detail(&HostId::LOCAL, "Local", detail)?;
                }
                std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
                let sample = collector.collect(&HostId::LOCAL, "Local")?;
                let mut processes = sample.processes.iter();
                let own = processes.find(|p| p.pid == std::process::id());
                Ok(own.map_or(0.0, |own| own.cpu_pct))
            };
            let cpu = own_cpu();
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            cpu
        });
        let cpu = readings.unwrap();
        assert!((1.0..300.0).contains(&cpu), "{cpu}");
    }

    #[test]
    fn traffic_is_counted_once() {
        for physical in ["en0", "eth0", "enp3s0", "wlan0", "wlp2s0"] {
            assert!(carries_own_traffic(physical));
        }
        for repeated in ["bridge0", "awdl0", "docker0", "veth12ab", "br-1f2e"] {
            assert!(!carries_own_traffic(repeated));
        }
    }

    #[test]
    fn test_collect_local_telemetry() {
        let mut collector = LocalTelemetryCollector::new().unwrap();
        let summary = collector
            .collect_with_detail(&HostId::LOCAL, "Local", TelemetryDetail::Summary)
            .unwrap();
        assert!(!summary.cpu.per_core_pct.is_empty());
        assert!(summary.memory.total_bytes > 0);
        assert!(!summary.volumes.is_empty());
        assert!(summary.network.is_some());
        assert!(summary.processes.is_empty());
        let snap = collector.collect(&HostId::LOCAL, "Local").unwrap();
        assert!(snap.host.core_count > 0);
        assert!(snap.memory.total_bytes > 0);
        assert!(!snap.processes.is_empty());
        assert!(
            collector
                .collect_with_detail(&HostId::LOCAL, "Local", TelemetryDetail::Summary)
                .unwrap()
                .processes
                .is_empty()
        );
    }
}

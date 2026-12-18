use crate::hosts::{HostKind, HostProfile};
use crate::provision::{self, AgentStatus};
use crate::ssh::SshEndpoint;
use anyhow::Result;
use heft_core::dupes::DuplicateReport;
use heft_core::resources::{ProcessInfo, TelemetrySnapshot};
use heft_core::tree::DiskTree;
use heft_scanner::actions::{self, ActionOutcome};
use heft_scanner::disk::{ScanOptions, ScanProgress, scan_disk_streaming};
use heft_scanner::dupes::find_duplicates;
use heft_scanner::resources::LocalTelemetryCollector;
use parking_lot::Mutex;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct ScanReport {
    pub tree: DiskTree,
    pub used_agent: bool,
}

#[derive(Debug, Clone)]
pub struct TelemetryReport {
    pub snapshot: TelemetrySnapshot,
    pub used_agent: bool,
}

pub trait HostTransport: Send + Sync {
    fn ensure_agent(&self, on_status: &mut dyn FnMut(&str)) -> Result<AgentStatus>;

    fn scan_disk(
        &self,
        path: &str,
        options: &ScanOptions,
        progress: Arc<ScanProgress>,
        on_progress: &mut dyn FnMut(u64, u64, &str),
        on_partial: &(dyn Fn(DiskTree) + Send + Sync),
    ) -> Result<ScanReport>;

    fn poll_telemetry(&self) -> Result<TelemetryReport>;

    fn find_dupes(&self, path: &str, min_size: u64) -> Result<DuplicateReport>;

    fn delete_paths(&self, paths: &[String], permanent: bool) -> Result<ActionOutcome>;

    fn signal_process(&self, proc_info: &ProcessInfo, force: bool) -> Result<ActionOutcome>;
}

pub struct LocalTransport {
    host_id: String,
    label: String,
    collector: Mutex<Option<LocalTelemetryCollector>>,
}

impl LocalTransport {
    pub fn new(host_id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            host_id: host_id.into(),
            label: label.into(),
            collector: Mutex::new(None),
        }
    }
}

impl HostTransport for LocalTransport {
    fn ensure_agent(&self, _on_status: &mut dyn FnMut(&str)) -> Result<AgentStatus> {
        Ok(AgentStatus::Ready("local".to_string()))
    }

    fn scan_disk(
        &self,
        path: &str,
        options: &ScanOptions,
        progress: Arc<ScanProgress>,
        _on_progress: &mut dyn FnMut(u64, u64, &str),
        on_partial: &(dyn Fn(DiskTree) + Send + Sync),
    ) -> Result<ScanReport> {
        let tree = scan_disk_streaming(Path::new(path), options, progress, on_partial)?;
        Ok(ScanReport {
            tree,
            used_agent: true,
        })
    }

    fn poll_telemetry(&self) -> Result<TelemetryReport> {
        let mut guard = self.collector.lock();
        let collector = match guard.as_mut() {
            Some(collector) => collector,
            None => guard.insert(LocalTelemetryCollector::new()?),
        };
        let snapshot = collector.collect(&self.host_id, &self.label)?;
        Ok(TelemetryReport {
            snapshot,
            used_agent: true,
        })
    }

    fn find_dupes(&self, path: &str, min_size: u64) -> Result<DuplicateReport> {
        find_duplicates(Path::new(path), min_size)
    }

    fn delete_paths(&self, paths: &[String], permanent: bool) -> Result<ActionOutcome> {
        Ok(actions::delete_paths(paths, permanent))
    }

    fn signal_process(&self, proc_info: &ProcessInfo, force: bool) -> Result<ActionOutcome> {
        Ok(actions::signal_process(proc_info.pid, force))
    }
}

pub struct SshTransport {
    endpoint: SshEndpoint,
}

impl SshTransport {
    pub fn new(endpoint: SshEndpoint) -> Self {
        Self { endpoint }
    }
}

impl HostTransport for SshTransport {
    fn ensure_agent(&self, on_status: &mut dyn FnMut(&str)) -> Result<AgentStatus> {
        provision::ensure_agent(&self.endpoint, on_status)
    }

    fn scan_disk(
        &self,
        path: &str,
        options: &ScanOptions,
        _progress: Arc<ScanProgress>,
        on_progress: &mut dyn FnMut(u64, u64, &str),
        _on_partial: &(dyn Fn(DiskTree) + Send + Sync),
    ) -> Result<ScanReport> {
        let (tree, used_agent) = self
            .endpoint
            .scan_disk(path, options.max_depth, |f, b, p| {
                on_progress(f, b, p);
            })?;
        Ok(ScanReport { tree, used_agent })
    }

    fn poll_telemetry(&self) -> Result<TelemetryReport> {
        let (snapshot, used_agent) = self.endpoint.poll_telemetry()?;
        Ok(TelemetryReport {
            snapshot,
            used_agent,
        })
    }

    fn find_dupes(&self, path: &str, min_size: u64) -> Result<DuplicateReport> {
        self.endpoint.find_dupes(path, min_size)
    }

    fn delete_paths(&self, paths: &[String], permanent: bool) -> Result<ActionOutcome> {
        self.endpoint.delete_paths(paths, permanent)
    }

    fn signal_process(&self, proc_info: &ProcessInfo, force: bool) -> Result<ActionOutcome> {
        self.endpoint.signal_process(proc_info, force)
    }
}

pub fn build_transport(profile: &HostProfile) -> Arc<dyn HostTransport> {
    match &profile.kind {
        HostKind::Local => Arc::new(LocalTransport::new(&profile.id, &profile.label)),
        kind @ HostKind::Ssh { .. } => {
            let ep =
                SshEndpoint::from_host(&profile.id, &profile.label, kind).expect("SSH endpoint");
            Arc::new(SshTransport::new(ep))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_transport_scans_and_enforces_protection() -> Result<()> {
        let host = build_transport(&HostProfile::local());
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("sample"), b"sample")?;
        let scan = host.scan_disk(
            dir.path().to_str().unwrap(),
            &ScanOptions::default(),
            Arc::default(),
            &mut |_, _, _| {},
            &|_| {},
        )?;
        assert_eq!(scan.tree.total_files(), 1);
        let path = dir.path().join(".").join("sample");
        let result = host.delete_paths(&[path.to_string_lossy().into_owned()], false)?;
        assert!(!result.ok);
        assert_eq!(std::fs::read(dir.path().join("sample"))?, b"sample");
        Ok(())
    }
}

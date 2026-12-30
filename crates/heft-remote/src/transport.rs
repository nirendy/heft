use crate::hosts::{HostKind, HostProfile};
use crate::machine::{Machine, Machines};
use crate::provision::{self, AgentStatus, AgentTask};
use crate::ssh::{AgentSession, SshEndpoint};
use anyhow::Result;
use heft_core::HostId;
use heft_core::action::{Action, ActionOutcome};
use heft_core::dupes::DuplicateReport;
use heft_core::listing::{ListError, ListOutcome, ListTarget};
use heft_core::resources::{TelemetryDetail, TelemetrySnapshot};
use heft_core::tree::DiskTree;
use heft_scanner::LocalTelemetryCollector;
use heft_scanner::execute_streaming;
use heft_scanner::find_duplicates;
use heft_scanner::{ScanOptions, ScanProgress, scan_disk_streaming};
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
    fn ensure_agent(&self, task: AgentTask, on_status: &mut dyn FnMut(&str))
    -> Result<AgentStatus>;

    fn scan_disk(
        &self,
        path: &str,
        options: &ScanOptions,
        progress: Arc<ScanProgress>,
        on_progress: &mut dyn FnMut(u64, u64, &str),
        on_partial: &(dyn Fn(DiskTree) + Send + Sync),
    ) -> Result<ScanReport>;

    fn poll_telemetry(&self, detail: TelemetryDetail) -> Result<TelemetryReport>;

    fn find_dupes(&self, path: &str, min_size: u64) -> Result<DuplicateReport>;

    fn list(&self, _: &ListTarget) -> ListOutcome {
        Err(ListError::Unavailable)
    }

    fn execute(&self, action: Action, on_removed: &mut dyn FnMut(&str)) -> ActionOutcome;
}

pub fn build_transport(profile: &HostProfile, machines: &Machines) -> Arc<dyn HostTransport> {
    match &profile.kind {
        HostKind::Local => Arc::new(LocalTransport::new(profile.id.clone(), &profile.label)),
        HostKind::Ssh {
            target,
            user,
            port,
            identity_file,
            ..
        } => Arc::new(SshTransport {
            machines: machines.clone(),
            machine: Default::default(),
            browsing: Default::default(),
            endpoint: SshEndpoint {
                id: profile.id.clone(),
                label: profile.label.clone(),
                target: target.clone(),
                user: user.clone(),
                port: *port,
                identity_file: identity_file.clone(),
            },
        }),
    }
}

struct LocalTransport {
    host_id: HostId,
    label: String,
    collector: Mutex<Option<LocalTelemetryCollector>>,
}

impl LocalTransport {
    fn new(host_id: HostId, label: impl Into<String>) -> Self {
        Self {
            host_id,
            label: label.into(),
            collector: Mutex::new(None),
        }
    }
}

impl HostTransport for LocalTransport {
    fn ensure_agent(&self, _: AgentTask, _: &mut dyn FnMut(&str)) -> Result<AgentStatus> {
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

    fn poll_telemetry(&self, detail: TelemetryDetail) -> Result<TelemetryReport> {
        let mut guard = self.collector.lock();
        let collector = match guard.as_mut() {
            Some(collector) => collector,
            None => guard.insert(LocalTelemetryCollector::for_detail(detail)?),
        };
        let snapshot = collector.collect_with_detail(&self.host_id, &self.label, detail)?;
        Ok(TelemetryReport {
            snapshot,
            used_agent: true,
        })
    }

    fn find_dupes(&self, path: &str, min_size: u64) -> Result<DuplicateReport> {
        find_duplicates(Path::new(path), min_size)
    }

    fn list(&self, target: &ListTarget) -> ListOutcome {
        heft_scanner::list(target)
    }

    fn execute(&self, action: Action, on_removed: &mut dyn FnMut(&str)) -> ActionOutcome {
        execute_streaming(action, on_removed)
    }
}

struct SshTransport {
    machines: Machines,
    machine: Mutex<Option<Arc<Machine>>>,
    browsing: SessionSlot,
    endpoint: SshEndpoint,
}

#[derive(Default)]
struct SessionSlot(Mutex<Option<Arc<AgentSession>>>);

impl SessionSlot {
    fn session(&self, endpoint: &SshEndpoint) -> Arc<AgentSession> {
        let mut slot = self.0.lock();
        let session = slot.get_or_insert_with(|| Arc::new(AgentSession::start(endpoint)));
        Arc::clone(session)
    }

    fn renew(&self) {
        self.0.lock().take();
    }
}

impl SshTransport {
    fn machine(&self) -> Result<Arc<Machine>> {
        let mut known = self.machine.lock();
        if let Some(machine) = &*known {
            return Ok(Arc::clone(machine));
        }
        let machine = self
            .machines
            .identified_as(self.endpoint.identify_machine()?);
        Ok(Arc::clone(known.insert(machine)))
    }
}

impl HostTransport for SshTransport {
    fn ensure_agent(
        &self,
        task: AgentTask,
        on_status: &mut dyn FnMut(&str),
    ) -> Result<AgentStatus> {
        let status = provision::ensure_agent(&self.endpoint, task, on_status);
        if let Some(machine) = &*self.machine.lock() {
            machine.reconnect();
        }
        self.browsing.renew();
        if let Ok(AgentStatus::Ready(current)) = &status {
            let (endpoint, current) = (self.endpoint.clone(), current.clone());
            std::thread::spawn(move || provision::remove_outdated_agents(&endpoint, &current));
        }
        status
    }

    fn scan_disk(
        &self,
        path: &str,
        options: &ScanOptions,
        _progress: Arc<ScanProgress>,
        on_progress: &mut dyn FnMut(u64, u64, &str),
        _on_partial: &(dyn Fn(DiskTree) + Send + Sync),
    ) -> Result<ScanReport> {
        let (tree, used_agent) = self.endpoint.scan_disk(
            path,
            options.max_depth,
            options.include_hidden,
            |f, b, p| {
                on_progress(f, b, p);
            },
        )?;
        Ok(ScanReport { tree, used_agent })
    }

    fn poll_telemetry(&self, detail: TelemetryDetail) -> Result<TelemetryReport> {
        let machine = self.machine()?;
        let (snapshot, used_agent) = self
            .endpoint
            .poll_telemetry(&machine, detail)
            .inspect_err(|_| *self.machine.lock() = None)?;
        Ok(TelemetryReport {
            snapshot,
            used_agent,
        })
    }

    fn find_dupes(&self, path: &str, min_size: u64) -> Result<DuplicateReport> {
        self.endpoint.find_dupes(path, min_size)
    }

    fn list(&self, target: &ListTarget) -> ListOutcome {
        let session = self.browsing.session(&self.endpoint);
        self.endpoint.list(&session, target)
    }

    fn execute(&self, action: Action, _: &mut dyn FnMut(&str)) -> ActionOutcome {
        self.endpoint.execute(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_transport_scans_and_enforces_protection() -> Result<()> {
        let host = build_transport(&HostProfile::local(), &Machines::default());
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
        let result = host.execute(
            Action::Remove {
                targets: vec![heft_core::action::RemovalTarget {
                    identity: scan
                        .tree
                        .identity_at(path.canonicalize()?.to_str().unwrap())
                        .unwrap(),
                    path: path.to_string_lossy().into_owned(),
                }],
                mode: heft_core::action::RemovalMode::Trash,
            },
            &mut |_| {},
        );
        assert!(matches!(
            result,
            Err(heft_core::action::ActionError::BlockedPath {
                reason: heft_core::safety::Protection::AmbiguousPath,
                ..
            })
        ));
        assert_eq!(std::fs::read(dir.path().join("sample"))?, b"sample");
        Ok(())
    }
}

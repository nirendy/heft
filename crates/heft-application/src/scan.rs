use crate::{WorkerCommand, WorkerHandle};
use heft_core::snapshot::{HostSnapshot, SnapshotMeta};
use heft_core::tree::DiskTree;
use heft_core::{
    HostId,
    cleanable::{CleanableFinding, detect_cleanables},
};
use heft_lenses::{CoverageAudit, LensConfig, LensEngine};
use heft_remote::HostTransport;
use heft_scanner::ScanOptions;
use heft_scanner::ScanProgress;
use std::sync::{Arc, Mutex, atomic::Ordering};

pub struct ScanState {
    host: HostId,
    evidence: Evidence,
    saved: Option<SnapshotMeta>,
    findings: Vec<CleanableFinding>,
    audit: Option<CoverageAudit>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum ScanFailure {
    HostUnavailable,
    WorkerUnavailable,
    Transport(String),
}
#[derive(Debug, PartialEq, Eq)]
pub enum ScanChange {
    Preview,
    DirectoryEstimate,
    Completed,
    Failed(ScanFailure),
}

impl ScanState {
    pub fn new(host: HostId) -> Self {
        Self {
            host,
            evidence: Evidence::Empty,
            saved: None,
            findings: Vec::new(),
            audit: None,
        }
    }

    pub fn start<A>(
        &mut self,
        worker: &WorkerHandle<A>,
        path: &str,
        options: ScanOptions,
        lenses: &LensConfig,
    ) -> Result<(), ScanFailure> {
        let request = ScanRequest {
            host_id: self.host.clone(),
            path: path.into(),
            options,
            lens_cfg: lenses.clone(),
            ticket: self.begin(),
        };
        worker
            .tx
            .send(WorkerCommand::StartDiskScan(request))
            .map_err(|_| {
                self.cancel();
                ScanFailure::WorkerUnavailable
            })
    }

    pub fn inspect_saved(&mut self, snapshot: &mut HostSnapshot) -> bool {
        if snapshot.meta.host_id != self.host {
            return false;
        }
        let Some(tree) = snapshot.disk.take() else {
            return false;
        };
        self.cancel();
        self.clear_findings();
        self.saved = Some(snapshot.meta.clone());
        self.evidence = Evidence::Inspection(Arc::new(tree));
        true
    }

    pub fn inspected_snapshot(&self) -> Option<&SnapshotMeta> {
        if matches!(self.evidence, Evidence::Inspection(_)) {
            self.saved.as_ref()
        } else {
            None
        }
    }

    pub fn refresh_audit<A>(&self, worker: &WorkerHandle<A>, lenses: &LensConfig) {
        if let Some(tree) = self.tree() {
            let _ = worker.tx.send(WorkerCommand::RecomputeAudit {
                host_id: self.host.clone(),
                tree: tree.clone(),
                lens_cfg: lenses.clone(),
            });
        }
    }

    pub fn apply(&mut self, update: ScanUpdate) -> Option<ScanChange> {
        match update.0 {
            Delivery::Audit { tree, audit } => {
                if self
                    .tree()
                    .is_some_and(|current| Arc::ptr_eq(current, &tree))
                {
                    self.audit = Some(audit);
                }
                None
            }
            Delivery::Progress {
                ticket,
                files,
                bytes,
                current_path,
            } => {
                self.report(&ticket, files, bytes, current_path);
                None
            }
            Delivery::Preview { ticket } => {
                let tree = ticket.take_preview()?;
                self.preview(&ticket, tree).then_some(ScanChange::Preview)
            }
            Delivery::DirectoryEstimate { ticket, tree } => self
                .finish_estimate(&ticket, tree)
                .then_some(ScanChange::DirectoryEstimate),
            Delivery::Complete {
                ticket,
                tree,
                cleanables,
            } => {
                if !self.complete(&ticket, tree) {
                    return None;
                }
                self.findings = cleanables;
                self.audit = None;
                Some(ScanChange::Completed)
            }
            Delivery::Failed { ticket, reason } => {
                self.fail(&ticket).then_some(ScanChange::Failed(reason))
            }
        }
    }

    pub fn cleanables(&self) -> &[CleanableFinding] {
        &self.findings
    }
    pub fn audit(&self) -> Option<&CoverageAudit> {
        self.audit.as_ref()
    }

    pub fn directory_estimate(&self) -> bool {
        matches!(self.evidence, Evidence::DirectoryEstimate(_))
    }

    pub fn tree(&self) -> Option<&Arc<DiskTree>> {
        match &self.evidence {
            Evidence::Empty => None,
            Evidence::Inspection(tree)
            | Evidence::DirectoryEstimate(tree)
            | Evidence::Live(tree) => Some(tree),
            Evidence::Running(scan) => scan.tree.as_ref(),
        }
    }

    pub fn live_disk(&self) -> Option<&Arc<DiskTree>> {
        match &self.evidence {
            Evidence::Live(tree) => Some(tree),
            _ => None,
        }
    }

    pub fn cancel(&mut self) {
        if let Evidence::Running(scan) = &mut self.evidence {
            scan.ticket.0.cancel.store(true, Ordering::Release);
            self.evidence = scan
                .tree
                .take()
                .map_or(Evidence::Empty, Evidence::Inspection);
        }
    }

    pub fn running(&self) -> bool {
        matches!(self.evidence, Evidence::Running(_))
    }

    pub fn progress(&self) -> (u64, u64, String) {
        let Evidence::Running(scan) = &self.evidence else {
            return Default::default();
        };
        scan.remote.clone().unwrap_or_else(|| {
            (
                scan.ticket.0.files.load(Ordering::Relaxed),
                scan.ticket.0.bytes.load(Ordering::Relaxed),
                scan.ticket.0.current_path.read().clone(),
            )
        })
    }

    fn clear_findings(&mut self) {
        self.findings.clear();
        self.audit = None;
    }

    fn begin(&mut self) -> ScanTicket {
        self.cancel();
        let ticket = ScanTicket(Arc::default(), Arc::default());
        self.evidence = Evidence::Running(RunningScan {
            ticket: ticket.clone(),
            tree: if self.directory_estimate() {
                None
            } else {
                self.tree().cloned()
            },
            remote: None,
        });
        ticket
    }

    fn preview(&mut self, ticket: &ScanTicket, tree: Arc<DiskTree>) -> bool {
        let Some(scan) = self.current(ticket) else {
            return false;
        };
        scan.tree = Some(tree);
        self.saved = None;
        self.clear_findings();
        true
    }

    fn finish_estimate(&mut self, ticket: &ScanTicket, tree: Arc<DiskTree>) -> bool {
        if self.current(ticket).is_none() {
            return false;
        }
        self.saved = None;
        self.clear_findings();
        self.evidence = Evidence::DirectoryEstimate(tree);
        true
    }

    fn complete(&mut self, ticket: &ScanTicket, tree: Arc<DiskTree>) -> bool {
        if self.current(ticket).is_none() {
            return false;
        }
        self.saved = None;
        self.evidence = Evidence::Live(tree);
        true
    }

    fn fail(&mut self, ticket: &ScanTicket) -> bool {
        if self.current(ticket).is_none() {
            return false;
        }
        self.cancel();
        true
    }

    fn report(&mut self, ticket: &ScanTicket, files: u64, bytes: u64, path: String) {
        if let Some(scan) = self.current(ticket) {
            scan.remote = Some((files, bytes, path));
        }
    }

    fn current(&mut self, ticket: &ScanTicket) -> Option<&mut RunningScan> {
        match &mut self.evidence {
            Evidence::Running(scan) if Arc::ptr_eq(&scan.ticket.0, &ticket.0) => Some(scan),
            _ => None,
        }
    }
}

#[derive(Clone)]
struct ScanTicket(Arc<ScanProgress>, Arc<Mutex<Option<Arc<DiskTree>>>>);

impl ScanTicket {
    fn queue_preview(&self, tree: DiskTree) -> bool {
        self.1
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(Arc::new(tree))
            .is_none()
    }

    fn take_preview(&self) -> Option<Arc<DiskTree>> {
        self.1.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

#[derive(Default)]
enum Evidence {
    #[default]
    Empty,
    Inspection(Arc<DiskTree>),
    DirectoryEstimate(Arc<DiskTree>),
    Running(RunningScan),
    Live(Arc<DiskTree>),
}

struct RunningScan {
    ticket: ScanTicket,
    tree: Option<Arc<DiskTree>>,
    remote: Option<(u64, u64, String)>,
}

pub struct ScanRequest {
    pub(super) host_id: HostId,
    path: String,
    options: ScanOptions,
    lens_cfg: LensConfig,
    ticket: ScanTicket,
}

pub struct ScanUpdate(Delivery);

enum Delivery {
    Progress {
        ticket: ScanTicket,
        files: u64,
        bytes: u64,
        current_path: String,
    },
    Preview {
        ticket: ScanTicket,
    },
    DirectoryEstimate {
        ticket: ScanTicket,
        tree: Arc<DiskTree>,
    },
    Complete {
        ticket: ScanTicket,
        tree: Arc<DiskTree>,
        cleanables: Vec<CleanableFinding>,
    },
    Failed {
        ticket: ScanTicket,
        reason: ScanFailure,
    },
    Audit {
        tree: Arc<DiskTree>,
        audit: CoverageAudit,
    },
}

impl ScanRequest {
    pub(super) fn dispatch(
        self,
        client: Option<Arc<dyn HostTransport>>,
        send: impl Fn(ScanUpdate) + Send + Sync + 'static,
    ) {
        let Some(client) = client else {
            send(ScanUpdate(Delivery::Failed {
                ticket: self.ticket,
                reason: ScanFailure::HostUnavailable,
            }));
            return;
        };
        std::thread::spawn(move || self.run(client.as_ref(), send));
    }

    fn run(self, client: &dyn HostTransport, send: impl Fn(ScanUpdate) + Sync) {
        let ticket = self.ticket;
        #[cfg(feature = "diagnostics")]
        let measurement = crate::diagnostics::Operation::Scan.start();
        let result = client.scan_disk(
            &self.path,
            &self.options,
            ticket.0.clone(),
            &mut |files, bytes, path| {
                send(ScanUpdate(Delivery::Progress {
                    ticket: ticket.clone(),
                    files,
                    bytes,
                    current_path: path.to_owned(),
                }))
            },
            &|tree| {
                if ticket.queue_preview(tree) {
                    send(ScanUpdate(Delivery::Preview {
                        ticket: ticket.clone(),
                    }));
                }
            },
        );
        #[cfg(feature = "diagnostics")]
        drop(measurement);
        let report = match result {
            Ok(report) => report,
            Err(error) => {
                send(ScanUpdate(Delivery::Failed {
                    ticket,
                    reason: ScanFailure::Transport(error.to_string()),
                }));
                return;
            }
        };
        let tree = Arc::new(report.tree);
        if !report.used_agent {
            send(ScanUpdate(Delivery::DirectoryEstimate { ticket, tree }));
            return;
        }
        let cleanables = detect_cleanables(&tree, Some(&self.lens_cfg.home));
        send(ScanUpdate(Delivery::Complete {
            ticket,
            tree: tree.clone(),
            cleanables,
        }));
        if let Some(update) = ScanUpdate::audit(tree, self.lens_cfg) {
            send(update);
        }
    }
}

impl ScanUpdate {
    pub(super) fn audit(tree: Arc<DiskTree>, lenses: LensConfig) -> Option<Self> {
        let engine = LensEngine::new(lenses).ok()?;
        #[cfg(feature = "diagnostics")]
        let _measurement = crate::diagnostics::Operation::Audit.start();
        let audit = engine.audit_disk(&tree);
        Some(Self(Delivery::Audit { tree, audit }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn obsolete_events_never_replace_current_progress_or_finish_a_new_scan() {
        let mut scan = ScanState::new(HostId::LOCAL);
        let old = scan.begin();
        let current = scan.begin();
        assert!(old.0.cancel.load(Ordering::Acquire));
        scan.report(&current, 2, 8, "current".into());
        scan.report(&old, 3, 9, "late".into());
        assert!(!scan.fail(&old));
        assert_eq!(scan.progress(), (2, 8, "current".into()));
        assert!(scan.fail(&current));
        assert!(!scan.fail(&current));
        assert!(!scan.running());
        let estimate = scan.begin();
        let tree = Arc::new(DiskTree::new("/demo"));
        assert!(!scan.finish_estimate(&old, tree.clone()));
        assert!(scan.finish_estimate(&estimate, tree.clone()));
        assert!(scan.directory_estimate());
        assert!(scan.tree().is_some());
        assert!(!scan.complete(&estimate, tree));
        assert!(scan.live_disk().is_none());
        let retry = scan.begin();
        assert!(scan.fail(&retry));
        assert!(scan.tree().is_none());
    }

    #[test]
    fn inspection_never_becomes_live_evidence() {
        let mut host = ScanState::new(HostId::LOCAL);
        let ticket = host.begin();
        let tree = Arc::new(DiskTree::new("/demo"));
        let mut saved = HostSnapshot::capture(
            HostId::ssh("another-host"),
            "demo",
            "saved",
            heft_core::snapshot::CaptureData {
                disk: Some(&tree),
                telemetry: None,
                telemetry_history: Vec::new(),
            },
            Default::default(),
            0,
        );
        assert!(!host.inspect_saved(&mut saved));
        assert!(host.complete(&ticket, tree.clone()));
        assert!(host.live_disk().is_some());
        saved.meta.host_id = HostId::LOCAL;
        assert!(host.inspect_saved(&mut saved));
        assert_eq!(
            host.inspected_snapshot().map(|m| &m.id),
            Some(&saved.meta.id)
        );
        assert!(host.live_disk().is_none());
        assert!(!host.complete(&ticket, tree.clone()));
        let next = host.begin();
        assert!(host.inspected_snapshot().is_none());
        assert!(host.preview(&next, tree.clone()));
        assert!(host.live_disk().is_none());
        assert!(host.complete(&next, tree));
        assert!(host.live_disk().is_some());
        let failed = host.begin();
        assert!(host.fail(&failed));
        assert!(host.tree().is_some());
        assert!(host.inspected_snapshot().is_none());
        assert!(host.live_disk().is_none());
    }

    #[test]
    fn missing_host_ends_the_scan() {
        use crate::{WorkerEvent, spawn_worker};
        use heft_core::action::Action;
        let worker = spawn_worker::<(HostId, Action)>(vec![], Default::default(), || {});
        let mut scan = ScanState::new(HostId::LOCAL);
        scan.start(
            &worker,
            "/unused",
            Default::default(),
            &heft_lenses::starter_config("/unused"),
        )
        .unwrap();
        let WorkerEvent::Scan { host_id, update } = worker
            .rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap()
        else {
            panic!("expected scan failure")
        };
        assert_eq!(host_id, HostId::LOCAL);
        assert_eq!(
            scan.apply(update),
            Some(ScanChange::Failed(ScanFailure::HostUnavailable))
        );
        assert!(!scan.running());
    }
}

use crate::{WorkerCommand, WorkerHandle};
use heft_core::action::{PathFailure, RemovalFailure};
use heft_core::snapshot::{HostSnapshot, SnapshotMeta};
use heft_core::tree::DiskTree;
use heft_core::{HostId, cleanable::CleanableFinding};
use heft_lenses::{CoverageAudit, LensEngine};
use heft_remote::HostTransport;
use heft_scanner::ScanOptions;
use heft_scanner::ScanProgress;
use std::sync::{Arc, atomic::Ordering};

pub struct ScanState {
    host: HostId,
    evidence: Evidence,
    saved: Option<SnapshotMeta>,
    lenses: std::sync::Weak<LensEngine>,
    findings: Option<Vec<CleanableFinding>>,
    audit: Option<Arc<CoverageAudit>>,
    used_agent: bool,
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
    Completed,
    Failed(ScanFailure),
}

impl ScanState {
    pub fn new(host: HostId) -> Self {
        Self {
            host,
            evidence: Evidence::Empty,
            saved: None,
            lenses: Default::default(),
            findings: None,
            audit: None,
            used_agent: true,
        }
    }

    pub fn start<A>(
        &mut self,
        worker: &WorkerHandle<A>,
        path: &str,
        options: ScanOptions,
    ) -> Result<(), ScanFailure> {
        self.launch(worker, path, options, None)
    }

    pub fn start_inside<A>(
        &mut self,
        worker: &WorkerHandle<A>,
        path: &str,
        options: ScanOptions,
    ) -> Result<(), ScanFailure> {
        let whole = self.settled_tree().filter(|tree| tree.covers(path));
        let whole = whole.cloned();
        self.launch(worker, path, options, whole)
    }

    fn launch<A>(
        &mut self,
        worker: &WorkerHandle<A>,
        path: &str,
        options: ScanOptions,
        whole: Option<Arc<DiskTree>>,
    ) -> Result<(), ScanFailure> {
        let ticket = self.begin(whole.is_some());
        let request = ScanRequest {
            host_id: self.host.clone(),
            path: path.into(),
            options,
            ticket,
            whole,
        };
        worker
            .tx
            .send(WorkerCommand::StartDiskScan(request))
            .map_err(|_| {
                self.cancel();
                ScanFailure::WorkerUnavailable
            })
    }

    pub fn inspect_saved(&mut self, snapshot: &HostSnapshot) -> bool {
        let Some(tree) = snapshot.disk.as_ref() else {
            return false;
        };
        if snapshot.meta.host_id != self.host {
            return false;
        }
        self.cancel();
        self.clear_findings();
        self.saved = Some(snapshot.meta.clone());
        self.evidence = Evidence::Inspection(Arc::new(tree.clone()));
        true
    }

    pub fn inspected_snapshot(&self) -> Option<&SnapshotMeta> {
        if matches!(self.evidence, Evidence::Inspection(_)) {
            self.saved.as_ref()
        } else {
            None
        }
    }

    pub fn refresh_audit<A>(&mut self, worker: &WorkerHandle<A>, lenses: &Arc<LensEngine>) {
        let revision = Arc::downgrade(lenses);
        if !self.lenses.ptr_eq(&revision) {
            self.clear_findings();
            self.lenses = revision;
        }
        if let Some(tree) = self.settled_tree() {
            let _ = worker.tx.send(WorkerCommand::RecomputeAudit {
                host_id: self.host.clone(),
                tree: tree.clone(),
                lenses: lenses.clone(),
            });
        }
    }

    pub fn apply(&mut self, update: ScanUpdate) -> Option<ScanChange> {
        match update.0 {
            Delivery::Audit {
                tree,
                lenses,
                audit,
                cleanables,
            } => {
                if self
                    .settled_tree()
                    .is_none_or(|current| !Arc::ptr_eq(current, &tree))
                    || !self.lenses.ptr_eq(&Arc::downgrade(&lenses))
                {
                    return None;
                }
                if self.saved.is_none() {
                    self.findings = Some(cleanables);
                }
                self.audit = Some(Arc::new(audit));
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
            Delivery::Preview { ticket, tree } => {
                self.preview(&ticket, tree).then_some(ScanChange::Preview)
            }
            Delivery::Complete {
                ticket,
                tree,
                used_agent,
            } => {
                if !self.complete(&ticket, tree) {
                    return None;
                }
                self.used_agent = used_agent;
                self.clear_findings();
                Some(ScanChange::Completed)
            }
            Delivery::Failed { ticket, reason } => {
                self.fail(&ticket).then_some(ScanChange::Failed(reason))
            }
        }
    }

    pub fn cleanables(&self) -> &[CleanableFinding] {
        if self.live_disk().is_none() {
            return &[];
        }
        self.findings.as_deref().unwrap_or_default()
    }
    pub fn checking_cleanup(&self) -> bool {
        self.findings.is_none() && self.live_disk().is_some()
    }
    pub fn audit(&self) -> Option<&Arc<CoverageAudit>> {
        self.audit.as_ref()
    }
    pub fn used_agent(&self) -> bool {
        self.used_agent
    }

    pub fn tree(&self) -> Option<&Arc<DiskTree>> {
        match &self.evidence {
            Evidence::Empty => None,
            Evidence::Inspection(tree) | Evidence::Live(tree) => Some(tree),
            Evidence::Running(scan) => scan.preview.as_ref().or(scan.previous.as_ref()),
        }
    }

    pub fn live_disk(&self) -> Option<&Arc<DiskTree>> {
        match &self.evidence {
            Evidence::Live(tree) => Some(tree),
            _ => None,
        }
    }

    pub fn settled_tree(&self) -> Option<&Arc<DiskTree>> {
        match &self.evidence {
            Evidence::Inspection(tree) | Evidence::Live(tree) => Some(tree),
            Evidence::Running(scan) if scan.merges => scan.previous.as_ref(),
            Evidence::Empty | Evidence::Running(_) => None,
        }
    }

    pub fn forget(&mut self, removed: &[String]) {
        let (Evidence::Inspection(tree) | Evidence::Live(tree)) = &mut self.evidence else {
            return;
        };
        let tree = Arc::make_mut(tree);
        for path in removed {
            tree.forget(path);
        }
        if let Some(findings) = &mut self.findings {
            findings.retain_mut(|finding| {
                finding.bytes = tree.get(finding.node_id).allocated_size;
                finding.bytes > 0
            });
        }
        self.audit = None;
    }

    pub fn invalidate_changed(&mut self, failures: &[PathFailure]) {
        let Evidence::Live(tree) = &mut self.evidence else {
            return;
        };
        for failure in failures {
            if failure.diagnostic == RemovalFailure::Changed
                && let Some(id) = tree.find_by_path(&failure.path)
            {
                Arc::make_mut(tree).get_mut(id).identity = None;
            }
        }
    }

    pub fn cancel(&mut self) {
        if let Evidence::Running(scan) = &mut self.evidence {
            scan.ticket.0.cancel.store(true, Ordering::Release);
            let settle = if scan.merges && scan.was_live {
                Evidence::Live
            } else {
                Evidence::Inspection
            };
            self.evidence = scan.previous.take().map_or(Evidence::Empty, settle);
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
        self.findings = None;
        self.audit = None;
    }

    fn begin(&mut self, merges: bool) -> ScanTicket {
        self.cancel();
        let was_live = matches!(self.evidence, Evidence::Live(_));
        let ticket = ScanTicket(Arc::default());
        self.evidence = Evidence::Running(RunningScan {
            ticket: ticket.clone(),
            previous: self.tree().cloned(),
            preview: None,
            remote: None,
            merges,
            was_live,
        });
        ticket
    }

    fn preview(&mut self, ticket: &ScanTicket, tree: Arc<DiskTree>) -> bool {
        let Some(scan) = self.current(ticket) else {
            return false;
        };
        scan.preview = Some(tree);
        true
    }

    fn complete(&mut self, ticket: &ScanTicket, tree: Arc<DiskTree>) -> bool {
        let Some(scan) = self.current(ticket) else {
            return false;
        };
        if scan.merges && !scan.was_live {
            self.evidence = Evidence::Inspection(tree);
        } else {
            self.saved = None;
            self.evidence = Evidence::Live(tree);
        }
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
struct ScanTicket(Arc<ScanProgress>);

#[derive(Default)]
enum Evidence {
    #[default]
    Empty,
    Inspection(Arc<DiskTree>),
    Running(RunningScan),
    Live(Arc<DiskTree>),
}

struct RunningScan {
    ticket: ScanTicket,
    previous: Option<Arc<DiskTree>>,
    preview: Option<Arc<DiskTree>>,
    remote: Option<(u64, u64, String)>,
    merges: bool,
    was_live: bool,
}

pub struct ScanRequest {
    pub(super) host_id: HostId,
    path: String,
    options: ScanOptions,
    ticket: ScanTicket,
    whole: Option<Arc<DiskTree>>,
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
        tree: Arc<DiskTree>,
    },
    Complete {
        ticket: ScanTicket,
        tree: Arc<DiskTree>,
        used_agent: bool,
    },
    Failed {
        ticket: ScanTicket,
        reason: ScanFailure,
    },
    Audit {
        tree: Arc<DiskTree>,
        audit: CoverageAudit,
        lenses: Arc<LensEngine>,
        cleanables: Vec<CleanableFinding>,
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
                let tree = if let Some(whole) = &self.whole {
                    let mut preview = DiskTree::clone(whole);
                    if !preview.graft(&tree) {
                        return;
                    }
                    preview
                } else {
                    tree
                };
                send(ScanUpdate(Delivery::Preview {
                    ticket: ticket.clone(),
                    tree: Arc::new(tree),
                }))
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
        let mut tree = report.tree;
        if let Some(whole) = self.whole {
            let mut whole = Arc::unwrap_or_clone(whole);
            whole.graft(&tree);
            tree = whole;
        }
        send(ScanUpdate(Delivery::Complete {
            ticket,
            tree: Arc::new(tree),
            used_agent: report.used_agent,
        }));
    }
}

impl ScanUpdate {
    pub(super) fn audit(tree: Arc<DiskTree>, lenses: Arc<LensEngine>) -> Self {
        #[cfg(feature = "diagnostics")]
        let _measurement = crate::diagnostics::Operation::Audit.start();
        let cleanables = lenses.find_cleanable(&tree);
        let audit = lenses.audit_disk(&tree);
        Self(Delivery::Audit {
            tree,
            lenses,
            audit,
            cleanables,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scanning_one_folder_keeps_the_sizes_around_it() {
        let mut scan = ScanState::new(HostId::LOCAL);
        let first = scan.begin(false);
        assert!(scan.settled_tree().is_none());
        let whole = Arc::new(DiskTree::new("/work"));
        scan.complete(&first, whole.clone());
        scan.begin(true);
        assert!(scan.running() && scan.settled_tree().is_some());
        scan.cancel();
        assert!(scan.live_disk().is_some());
        let last = scan.begin(true);
        assert!(scan.complete(&last, whole));
        assert!(scan.live_disk().is_some());
    }

    #[test]
    fn obsolete_events_never_replace_current_progress_or_finish_a_new_scan() {
        let mut scan = ScanState::new(HostId::LOCAL);
        let old = scan.begin(false);
        let current = scan.begin(false);
        assert!(old.0.cancel.load(Ordering::Acquire));
        scan.report(&current, 2, 8, "current".into());
        scan.report(&old, 3, 9, "late".into());
        assert!(!scan.fail(&old));
        assert_eq!(scan.progress(), (2, 8, "current".into()));
        assert!(scan.fail(&current));
        assert!(!scan.fail(&current));
        assert!(!scan.running());
    }

    #[test]
    fn inspection_never_becomes_live_evidence() {
        let mut host = ScanState::new(HostId::LOCAL);
        let ticket = host.begin(false);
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
            heft_core::snapshot::SnapshotScope::all(),
            0,
        );
        assert!(!host.inspect_saved(&saved));
        assert!(host.complete(&ticket, tree.clone()));
        assert!(host.live_disk().is_some());
        saved.meta.host_id = HostId::LOCAL;
        assert!(host.inspect_saved(&saved));
        assert_eq!(
            host.inspected_snapshot().map(|m| &m.id),
            Some(&saved.meta.id)
        );
        assert!(host.live_disk().is_none());
        assert!(!host.complete(&ticket, tree.clone()));
        let next = host.begin(false);
        assert!(host.inspected_snapshot().is_none());
        assert!(host.preview(&next, tree.clone()));
        assert!(host.live_disk().is_none());
        assert!(host.complete(&next, tree.clone()));
        let rescan = host.begin(false);
        assert!(host.preview(&rescan, Arc::new(DiskTree::new("/demo"))));
        assert!(host.live_disk().is_none());
        host.cancel();
        assert!(host.tree().is_some_and(|prior| Arc::ptr_eq(prior, &tree)));
        assert!(host.live_disk().is_none());

        let fresh = host.begin(false);
        assert!(host.complete(&fresh, tree.clone()));
        assert!(host.live_disk().is_some());
        let failed = host.begin(false);
        assert!(host.fail(&failed));
        assert!(host.inspected_snapshot().is_none());
        assert!(host.tree().is_some_and(|prior| Arc::ptr_eq(prior, &tree)));
        assert!(host.live_disk().is_none());
    }

    #[test]
    fn missing_host_ends_the_scan() {
        use crate::{WorkerEvent, spawn_worker};
        use heft_core::action::Action;
        let folder = tempfile::tempdir().unwrap();
        let worker =
            spawn_worker::<(HostId, Action)>(vec![], folder.path().join("snapshots"), || {});
        let mut scan = ScanState::new(HostId::LOCAL);
        scan.start(&worker, "/unused", Default::default()).unwrap();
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

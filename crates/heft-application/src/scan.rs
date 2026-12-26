use crate::{WorkerCommand, WorkerHandle};
use heft_core::action::{Placement, PlacementChange};
use heft_core::snapshot::{HostSnapshot, SnapshotMeta};
use heft_core::tree::DiskTree;
use heft_core::{HostId, cleanable::CleanableFinding};
use heft_lenses::{CoverageAudit, LensConfig, LensEngine};
use heft_remote::HostTransport;
use heft_scanner::ScanOptions;
use heft_scanner::ScanProgress;
use std::sync::{Arc, atomic::Ordering};

pub struct ScanState {
    host: HostId,
    evidence: Evidence,
    saved: Option<SnapshotMeta>,
    findings: Vec<CleanableFinding>,
    audit: Option<CoverageAudit>,
    used_agent: bool,
    unmeasured: Vec<String>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum ScanFailure {
    HostUnavailable,
    WorkerUnavailable,
    ScopeChanged,
    Transport(String),
}
#[derive(Debug, PartialEq, Eq)]
pub enum ScanChange {
    Preview,
    Completed(ScanSummary),
    Failed(ScanFailure),
}

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScanSummary {
    pub root: String,
    pub merged_into: Option<String>,
    pub files: u64,
    pub bytes: u64,
    pub unreadable: Option<u64>,
    pub unreadable_examples: Vec<String>,
    pub skipped_boundaries: usize,
    pub boundary_examples: Vec<String>,
}

impl ScanSummary {
    fn capture(tree: &DiskTree, local: Option<&ScanProgress>) -> Self {
        let mut boundaries = tree
            .nodes
            .iter()
            .filter(|n| n.kind == heft_core::tree::NodeKind::Mount);
        let boundary_examples: Vec<_> = boundaries
            .by_ref()
            .take(8)
            .map(|n| tree.full_path(n.id))
            .collect();
        Self {
            root: tree.root_path.clone(),
            merged_into: None,
            files: tree.total_files(),
            bytes: tree.total_bytes(),
            unreadable: local.map(|p| p.unreadable.load(Ordering::Relaxed)),
            unreadable_examples: local
                .map(|p| p.unreadable_examples.lock().clone())
                .unwrap_or_default(),
            skipped_boundaries: boundary_examples.len() + boundaries.count(),
            boundary_examples,
        }
    }
}

fn is_inside(path: &str, folder: &str) -> bool {
    std::path::Path::new(path).starts_with(folder)
}

fn refresh_scope(whole: &mut DiskTree, requested: &str, measured: &DiskTree) -> bool {
    heft_core::format::normalize_path(requested) == measured.root_path
        && whole.covers(&measured.root_path)
        && whole.graft(measured)
}

impl ScanState {
    pub fn new(host: HostId) -> Self {
        Self {
            host,
            evidence: Evidence::Empty,
            saved: None,
            findings: Vec::new(),
            audit: None,
            used_agent: true,
            unmeasured: Vec::new(),
        }
    }

    pub fn start<A>(
        &mut self,
        worker: &WorkerHandle<A>,
        path: &str,
        options: ScanOptions,
        lenses: &LensConfig,
    ) -> Result<(), ScanFailure> {
        self.launch(worker, path, options, lenses, None)
    }

    pub fn start_inside<A>(
        &mut self,
        worker: &WorkerHandle<A>,
        path: &str,
        options: ScanOptions,
        lenses: &LensConfig,
    ) -> Result<(), ScanFailure> {
        let whole = self.settled_tree().filter(|tree| tree.covers(path));
        let whole = whole.cloned();
        self.launch(worker, path, options, lenses, whole)
    }

    fn launch<A>(
        &mut self,
        worker: &WorkerHandle<A>,
        path: &str,
        options: ScanOptions,
        lenses: &LensConfig,
        whole: Option<Arc<DiskTree>>,
    ) -> Result<(), ScanFailure> {
        let ticket = self.begin(whole.is_some());
        let request = ScanRequest {
            host_id: self.host.clone(),
            path: path.into(),
            options,
            lens_cfg: lenses.clone(),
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
        self.unmeasured.clear();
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
            Delivery::Preview { ticket, tree } => {
                self.preview(&ticket, tree).then_some(ScanChange::Preview)
            }
            Delivery::Complete {
                ticket,
                tree,
                used_agent,
                cleanables,
                summary,
            } => {
                let changed_since_start = self.changed_during(&ticket);
                if !self.complete(&ticket, tree) {
                    return None;
                }
                self.unmeasured
                    .retain(|path| !is_inside(path, &summary.root));
                self.unmeasured.extend(changed_since_start);
                self.used_agent = used_agent;
                self.findings = cleanables;
                self.audit = None;
                Some(ScanChange::Completed(summary))
            }
            Delivery::Failed { ticket, reason } => {
                self.fail(&ticket).then_some(ScanChange::Failed(reason))
            }
        }
    }

    pub fn cleanables(&self) -> &[CleanableFinding] {
        if self.settled_tree().is_some() {
            &self.findings
        } else {
            &[]
        }
    }
    pub fn audit(&self) -> Option<&CoverageAudit> {
        self.settled_tree()?;
        self.audit.as_ref()
    }
    pub fn used_agent(&self) -> bool {
        self.used_agent
    }

    pub fn tree(&self) -> Option<&Arc<DiskTree>> {
        match &self.evidence {
            Evidence::Empty => None,
            Evidence::Inspection(tree) | Evidence::Live(tree) => Some(tree),
            Evidence::Running(scan) => scan.tree.as_ref(),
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
            Evidence::Running(scan) if scan.merges => scan.tree.as_ref(),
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
        self.findings
            .retain(|finding| tree.find_by_path(&finding.path).is_some());
    }

    pub fn settle(&mut self, change: PlacementChange, placed: &[Placement]) {
        let is_running = self.running();
        for item in placed {
            let source = item.from.as_deref();
            let gone = source.filter(|_| change != PlacementChange::Copied && !item.original_left);
            let damaged = source.filter(|_| change == PlacementChange::Moved && item.original_left);
            let has_left = |tree: &DiskTree| {
                item.copied && gone.is_some_and(|from| is_inside(&tree.root_path, from))
            };
            if !is_running && self.tree().is_some_and(|tree| has_left(tree)) {
                self.evidence = Evidence::Empty;
                self.unmeasured.clear();
                self.clear_findings();
            }
            let is_known = match &mut self.evidence {
                Evidence::Inspection(tree) | Evidence::Live(tree) => {
                    let tree = Arc::make_mut(tree);
                    match gone {
                        Some(from) if !item.copied => tree.relocate(from, &item.to),
                        Some(from) => {
                            tree.forget(from);
                            false
                        }
                        None if change == PlacementChange::FolderCreated => {
                            tree.add_empty_folder(&item.to)
                        }
                        None => false,
                    }
                }
                Evidence::Empty | Evidence::Running(_) => false,
            };
            let mut unmeasured: Vec<String> = Vec::new();
            unmeasured.extend(damaged.map(str::to_owned));
            unmeasured.extend(gone.filter(|_| is_running).map(str::to_owned));
            unmeasured.extend((!is_known).then(|| item.to.clone()));
            match &mut self.evidence {
                Evidence::Running(scan) => scan.changed.extend(unmeasured),
                Evidence::Inspection(tree) | Evidence::Live(tree) => {
                    unmeasured.retain(|path| is_inside(path, &tree.root_path));
                    self.unmeasured.extend(unmeasured);
                }
                Evidence::Empty => {}
            }
        }
        if let Some(tree) = self.settled_tree().cloned() {
            self.findings
                .retain(|finding| tree.find_by_path(&finding.path).is_some());
        }
    }

    pub fn is_outdated(&self, folder: &str) -> bool {
        let during = match &self.evidence {
            Evidence::Running(scan) => scan.changed.as_slice(),
            _ => &[],
        };
        let mut unmeasured = self.unmeasured.iter().chain(during);
        self.settled_tree().is_some_and(|tree| {
            unmeasured.any(|path| {
                is_inside(path, &tree.root_path)
                    && (is_inside(path, folder) || is_inside(folder, path))
            })
        })
    }

    fn changed_during(&mut self, ticket: &ScanTicket) -> Vec<String> {
        self.current(ticket)
            .map(|scan| std::mem::take(&mut scan.changed))
            .unwrap_or_default()
    }

    pub fn cancel(&mut self) {
        if let Evidence::Running(scan) = &mut self.evidence {
            self.unmeasured.append(&mut scan.changed);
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
        self.findings.clear();
        self.audit = None;
    }

    fn begin(&mut self, merges: bool) -> ScanTicket {
        self.cancel();
        let was_live = matches!(self.evidence, Evidence::Live(_));
        let ticket = ScanTicket(Arc::default());
        self.evidence = Evidence::Running(RunningScan {
            ticket: ticket.clone(),
            previous: self.tree().cloned(),
            tree: self.tree().cloned(),
            remote: None,
            merges,
            was_live,
            changed: Vec::new(),
        });
        ticket
    }

    fn preview(&mut self, ticket: &ScanTicket, tree: Arc<DiskTree>) -> bool {
        let Some(scan) = self.current(ticket) else {
            return false;
        };
        scan.tree = Some(tree);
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
    tree: Option<Arc<DiskTree>>,
    previous: Option<Arc<DiskTree>>,
    remote: Option<(u64, u64, String)>,
    merges: bool,
    was_live: bool,
    changed: Vec<String>,
}

pub struct ScanRequest {
    pub(super) host_id: HostId,
    path: String,
    options: ScanOptions,
    lens_cfg: LensConfig,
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
        cleanables: Vec<CleanableFinding>,
        summary: ScanSummary,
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
                if self.whole.is_none() {
                    send(ScanUpdate(Delivery::Preview {
                        ticket: ticket.clone(),
                        tree: Arc::new(tree),
                    }))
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
        let mut tree = report.tree;
        let local = (self.host_id == HostId::LOCAL).then_some(ticket.0.as_ref());
        let mut summary = ScanSummary::capture(&tree, local);
        if let Some(whole) = self.whole {
            let mut whole = Arc::unwrap_or_clone(whole);
            if !refresh_scope(&mut whole, &self.path, &tree) {
                send(ScanUpdate(Delivery::Failed {
                    ticket,
                    reason: ScanFailure::ScopeChanged,
                }));
                return;
            }
            summary.merged_into = Some(whole.root_path.clone());
            tree = whole;
        }
        let tree = Arc::new(tree);
        let engine = LensEngine::new(self.lens_cfg.clone());
        let cleanables = engine.map_or_else(|_| Vec::new(), |engine| engine.find_cleanable(&tree));
        send(ScanUpdate(Delivery::Complete {
            ticket,
            tree: tree.clone(),
            used_agent: report.used_agent,
            cleanables,
            summary,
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
    fn scoped_refresh_preserves_siblings_and_rejects_redirects() {
        use heft_core::tree::{EntryStats, NodeKind};
        let mut whole = DiskTree::new("/");
        let mut part = DiskTree::new("/Users");
        for (tree, size) in [(&mut whole, 9), (&mut part, 7)] {
            tree.add_child(
                tree.root(),
                "sample".into(),
                NodeKind::File,
                EntryStats {
                    logical_size: 30,
                    allocated_size: size,
                    file_count: 1,
                    mtime: 0,
                },
            );
            tree.finalize_sizes();
        }
        assert!(!refresh_scope(&mut whole, "/redirect", &part));
        assert!(!refresh_scope(&mut whole, "/", &DiskTree::new("/")));
        assert_eq!(whole.total_bytes(), 9);
        assert_eq!(ScanSummary::capture(&part, None).bytes, 7);
        assert!(refresh_scope(&mut whole, "/Users", &part));
        assert_eq!(whole.total_bytes(), 16);
        assert_eq!(whole.total_files(), 2);
        let mut scan = ScanState::new(HostId::LOCAL);
        let ticket = scan.begin(false);
        scan.complete(&ticket, Arc::new(whole));
        scan.audit = Some(CoverageAudit {
            total_bytes: 16,
            any_marked_bytes: 0,
            dimensions: vec![],
            conflicts: vec![],
        });
        let next = scan.begin(false);
        scan.preview(&next, Arc::new(part));
        assert!(scan.audit().is_none());
        scan.cancel();
        assert_eq!(scan.tree().unwrap().total_bytes(), 16);
        assert_eq!(scan.audit().unwrap().total_bytes, 16);
    }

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
    fn unmeasured_changes_stay_marked_until_a_later_scan_covers_them() {
        let placement = |from: Option<&str>, to: &str, copied| Placement {
            from: from.map(str::to_owned),
            to: to.to_owned(),
            copied,
            original_left: copied,
        };
        let measured = || {
            let mut tree = DiskTree::new("/work");
            for name in ["a", "b"] {
                assert!(tree.add_empty_folder(&format!("/work/{name}")));
            }
            Arc::new(tree)
        };
        let finish = |scan: &mut ScanState, ticket: ScanTicket, root: &str| {
            let mut summary = ScanSummary::capture(&measured(), None);
            summary.root = root.to_owned();
            scan.apply(ScanUpdate(Delivery::Complete {
                ticket,
                tree: measured(),
                used_agent: true,
                cleanables: Vec::new(),
                summary,
            }));
        };
        let mut scan = ScanState::new(HostId::LOCAL);
        let ticket = scan.begin(false);
        finish(&mut scan, ticket, "/work");

        let renamed = [placement(Some("/work/a"), "/work/z", false)];
        scan.settle(PlacementChange::Renamed, &renamed);
        let created = [placement(None, "/work/new", false)];
        scan.settle(PlacementChange::FolderCreated, &created);
        let tree = scan.settled_tree().unwrap();
        assert!(tree.find_by_path("/work/a").is_none());
        assert!(tree.find_by_path("/work/z").is_some() && tree.covers("/work/new"));
        assert!(!scan.is_outdated("/work"));

        let copied = [placement(Some("/work/z"), "/work/b/z", true)];
        scan.settle(PlacementChange::Copied, &copied);
        assert!(
            scan.settled_tree()
                .unwrap()
                .find_by_path("/work/z")
                .is_some()
        );
        assert!(scan.is_outdated("/work") && scan.is_outdated("/work/b"));
        assert!(!scan.is_outdated("/work/z"));

        let ticket = scan.begin(true);
        let renamed = [placement(Some("/work/z"), "/work/late", false)];
        scan.settle(PlacementChange::Renamed, &renamed);
        assert!(scan.is_outdated("/work/late"));
        finish(&mut scan, ticket, "/work/b");
        assert!(!scan.is_outdated("/work/b"));
        assert!(scan.is_outdated("/work") && scan.is_outdated("/work/z"));

        scan.begin(true);
        let moved = [placement(Some("/work/b"), "/elsewhere/b", true)];
        scan.settle(PlacementChange::Moved, &moved);
        scan.cancel();
        assert!(scan.is_outdated("/work/b"));
        let ticket = scan.begin(false);
        finish(&mut scan, ticket, "/work");
        assert!(!scan.is_outdated("/work"));

        let mut damaged = placement(Some("/work"), "/elsewhere/work", true);
        scan.settle(PlacementChange::Moved, std::slice::from_ref(&damaged));
        assert!(scan.is_outdated("/work"));
        damaged.original_left = false;
        scan.settle(PlacementChange::Moved, &[damaged]);
        assert!(scan.tree().is_none());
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
        assert!(host.complete(&next, tree));
        assert!(host.live_disk().is_some());
        let failed = host.begin(false);
        assert!(host.fail(&failed));
        assert!(host.tree().is_some());
        assert!(host.inspected_snapshot().is_none());
        assert!(host.live_disk().is_none());
    }

    #[test]
    fn missing_host_ends_the_scan() {
        use crate::{WorkerEvent, spawn_worker};
        use heft_core::action::Action;
        let worker = spawn_worker::<(HostId, Action)>(vec![], Default::default(), None, || {});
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

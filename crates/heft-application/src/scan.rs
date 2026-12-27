use heft_core::tree::DiskTree;
use heft_scanner::ScanProgress;
use std::sync::{Arc, Mutex, atomic::Ordering};

#[derive(Default)]
pub struct ScanState(Evidence);

#[derive(Clone)]
pub struct ScanTicket(
    pub(super) Arc<ScanProgress>,
    Arc<Mutex<Option<Arc<DiskTree>>>>,
);

impl ScanTicket {
    pub(super) fn queue_preview(&self, tree: DiskTree) -> bool {
        self.1
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(Arc::new(tree))
            .is_none()
    }

    pub fn take_preview(&self) -> Option<Arc<DiskTree>> {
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

impl ScanState {
    pub fn tree(&self) -> Option<&Arc<DiskTree>> {
        match &self.0 {
            Evidence::Empty => None,
            Evidence::Inspection(tree)
            | Evidence::DirectoryEstimate(tree)
            | Evidence::Live(tree) => Some(tree),
            Evidence::Running(scan) => scan.tree.as_ref(),
        }
    }

    pub fn live_disk(&self) -> Option<&Arc<DiskTree>> {
        match &self.0 {
            Evidence::Live(tree) => Some(tree),
            _ => None,
        }
    }

    pub fn inspect(&mut self, tree: Arc<DiskTree>) {
        self.cancel();
        self.0 = Evidence::Inspection(tree);
    }

    pub fn start(&mut self) -> ScanTicket {
        self.cancel();
        let ticket = ScanTicket(Arc::default(), Arc::default());
        self.0 = Evidence::Running(RunningScan {
            ticket: ticket.clone(),
            tree: match &self.0 {
                Evidence::Inspection(tree) | Evidence::Live(tree) => Some(tree.clone()),
                _ => None,
            },
            remote: None,
        });
        ticket
    }

    pub fn preview(&mut self, ticket: &ScanTicket, tree: Arc<DiskTree>) -> bool {
        let Some(scan) = self.current(ticket) else {
            return false;
        };
        scan.tree = Some(tree);
        true
    }

    pub fn directory_estimate(&self) -> bool {
        matches!(self.0, Evidence::DirectoryEstimate(_))
    }

    pub fn finish_estimate(&mut self, ticket: &ScanTicket, tree: Arc<DiskTree>) -> bool {
        if self.current(ticket).is_none() {
            return false;
        }
        self.0 = Evidence::DirectoryEstimate(tree);
        true
    }

    pub fn complete(&mut self, ticket: &ScanTicket, tree: Arc<DiskTree>) -> bool {
        if self.current(ticket).is_none() {
            return false;
        }
        self.0 = Evidence::Live(tree);
        true
    }

    pub fn fail(&mut self, ticket: &ScanTicket) -> bool {
        if self.current(ticket).is_none() {
            return false;
        }
        self.cancel();
        true
    }

    pub fn cancel(&mut self) {
        if let Evidence::Running(scan) = &mut self.0 {
            scan.ticket.0.cancel.store(true, Ordering::Release);
            self.0 = scan
                .tree
                .take()
                .map_or(Evidence::Empty, Evidence::Inspection);
        }
    }

    pub fn running(&self) -> bool {
        matches!(self.0, Evidence::Running(_))
    }

    pub fn report(&mut self, ticket: &ScanTicket, files: u64, bytes: u64, path: String) {
        if let Some(scan) = self.current(ticket) {
            scan.remote = Some((files, bytes, path));
        }
    }

    pub fn progress(&self) -> (u64, u64, String) {
        let Evidence::Running(scan) = &self.0 else {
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

    fn current(&mut self, ticket: &ScanTicket) -> Option<&mut RunningScan> {
        match &mut self.0 {
            Evidence::Running(scan) if Arc::ptr_eq(&scan.ticket.0, &ticket.0) => Some(scan),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn obsolete_events_never_replace_current_progress_or_finish_a_new_scan() {
        let mut scan = ScanState::default();
        let old = scan.start();
        let current = scan.start();
        assert!(old.0.cancel.load(Ordering::Acquire));
        scan.report(&current, 2, 8, "current".into());
        scan.report(&old, 3, 9, "late".into());
        assert!(!scan.fail(&old));
        assert_eq!(scan.progress(), (2, 8, "current".into()));
        assert!(scan.fail(&current));
        assert!(!scan.fail(&current));
        assert!(!scan.running());
        let estimate = scan.start();
        let tree = Arc::new(DiskTree::new("/demo"));
        assert!(!scan.finish_estimate(&old, tree.clone()));
        assert!(scan.finish_estimate(&estimate, tree.clone()));
        assert!(scan.directory_estimate());
        assert!(scan.tree().is_some());
        assert!(!scan.complete(&estimate, tree));
        assert!(scan.live_disk().is_none());
        let retry = scan.start();
        assert!(scan.fail(&retry));
        assert!(scan.tree().is_none());
    }
}

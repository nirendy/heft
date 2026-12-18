use heft_scanner::disk::ScanProgress;
use std::sync::{Arc, atomic::Ordering};

#[derive(Default)]
pub(crate) struct ActiveScan {
    ticket: Option<Arc<ScanProgress>>,
    remote: Option<(u64, u64, String)>,
}

impl ActiveScan {
    pub fn start(&mut self) -> Arc<ScanProgress> {
        self.cancel();
        self.ticket.insert(Arc::default()).clone()
    }
    pub fn cancel(&mut self) {
        if let Some(ticket) = self.ticket.take() {
            ticket.cancel.store(true, Ordering::Release);
        }
        self.remote = None;
    }
    pub fn running(&self) -> bool {
        self.ticket.is_some()
    }
    pub fn accepts(&self, ticket: &Arc<ScanProgress>) -> bool {
        self.ticket
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, ticket))
    }
    pub fn finish(&mut self, ticket: &Arc<ScanProgress>) -> bool {
        if !self.accepts(ticket) {
            return false;
        }
        *self = Self::default();
        true
    }
    pub fn report(&mut self, ticket: &Arc<ScanProgress>, files: u64, bytes: u64, path: String) {
        if self.accepts(ticket) {
            self.remote = Some((files, bytes, path));
        }
    }
    pub fn progress(&self) -> (u64, u64, String) {
        if let Some(remote) = &self.remote {
            return remote.clone();
        }
        self.ticket
            .as_ref()
            .map(|p| {
                (
                    p.files.load(Ordering::Relaxed),
                    p.bytes.load(Ordering::Relaxed),
                    p.current_path.read().clone(),
                )
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn obsolete_events_never_replace_current_progress_or_finish_a_new_scan() {
        let mut scan = ActiveScan::default();
        let old = scan.start();
        let current = scan.start();
        assert!(old.cancel.load(Ordering::Acquire));
        scan.report(&current, 2, 8, "current".into());
        scan.report(&old, 3, 9, "late".into());
        assert!(!scan.finish(&old));
        assert_eq!(scan.progress(), (2, 8, "current".into()));
        assert!(scan.finish(&current));
        assert!(!scan.finish(&current));
        assert!(!scan.running());
    }
}

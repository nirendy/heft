use anyhow::Result;
use heft_core::action::{PathFailure, RemovalFailure, TrashedItem};
use std::path::PathBuf;

const MOST_BATCHES: usize = 50;

pub struct UndoHistory {
    file: PathBuf,
    batches: Vec<Vec<TrashedItem>>,
    running: Vec<TrashedItem>,
}

impl UndoHistory {
    pub fn load(file: PathBuf) -> Self {
        let batches = std::fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_yaml_ng::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            file,
            batches,
            running: Vec::new(),
        }
    }

    pub fn record(&mut self, items: Vec<TrashedItem>) -> Result<()> {
        self.batches.push(items);
        let extra = self.batches.len().saturating_sub(MOST_BATCHES);
        self.batches.drain(..extra);
        self.save()
    }

    pub fn begin(&mut self) -> Option<Vec<TrashedItem>> {
        if !self.running.is_empty() {
            return None;
        }
        self.running = self.batches.pop()?;
        Some(self.running.clone())
    }

    pub fn finish(&mut self, failures: &[PathFailure]) -> Result<()> {
        let blocked = |item: &TrashedItem| {
            let same = failures.iter().find(|failed| failed.path == item.path);
            same.is_some_and(|failed| failed.diagnostic != RemovalFailure::Changed)
        };
        let mut retry = std::mem::take(&mut self.running);
        retry.retain(blocked);
        if !retry.is_empty() {
            self.batches.push(retry);
        }
        self.save()
    }

    pub fn cancel(&mut self) {
        let running = std::mem::take(&mut self.running);
        if !running.is_empty() {
            self.batches.push(running);
        }
    }

    fn save(&self) -> Result<()> {
        heft_config::save(&self.file, &self.batches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str) -> TrashedItem {
        TrashedItem {
            path: format!("/work/{name}"),
            trashed_as: format!("/bin/{name}"),
            identity: "1-2-3".parse().unwrap(),
        }
    }

    #[test]
    fn history_survives_a_restart_and_keeps_only_what_can_be_retried() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("undo.yaml");
        let mut undo = UndoHistory::load(file.clone());
        undo.record(vec![item("first")]).unwrap();
        undo.record(vec![item("a"), item("b"), item("c")]).unwrap();

        let mut undo = UndoHistory::load(file.clone());
        assert_eq!(undo.begin().unwrap().len(), 3);
        assert!(undo.begin().is_none());
        let failed = |name: &str, diagnostic| PathFailure {
            path: format!("/work/{name}"),
            diagnostic,
        };
        undo.finish(&[
            failed("b", RemovalFailure::Occupied),
            failed("c", RemovalFailure::Changed),
        ])
        .unwrap();

        let mut undo = UndoHistory::load(file);
        undo.begin().unwrap();
        undo.cancel();
        assert_eq!(undo.begin().unwrap(), [item("b")]);
        undo.finish(&[]).unwrap();
        assert_eq!(undo.begin().unwrap(), [item("first")]);
    }
}

use chrono::Utc;
use heft_application::ScanSummary;
use heft_core::HostId;
use heft_scanner::ScanOptions;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub host: HostId,
    pub path: String,
    pub options: ScanOptions,
    pub started_ms: i64,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Outcome {
    Completed(ScanSummary),
    Failed(String),
    Cancelled,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Record {
    pub request: Request,
    pub finished_ms: i64,
    pub outcome: Outcome,
}

#[derive(Default)]
pub struct History {
    pub active: HashMap<HostId, Request>,
    pub records: Vec<Record>,
    pub unreadable: usize,
}

impl History {
    pub fn load(dir: &Path) -> Self {
        let mut history = Self::default();
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                history.unreadable = usize::from(e.kind() != io::ErrorKind::NotFound);
                return history;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                history.unreadable += 1;
                continue;
            };
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "yaml") {
                continue;
            }
            let record = fs::read(path)
                .ok()
                .and_then(|bytes| serde_yaml_ng::from_slice(&bytes).ok());
            match record {
                Some(r) => history.records.push(r),
                None => history.unreadable += 1,
            }
        }
        history
            .records
            .sort_by_key(|r| std::cmp::Reverse(r.finished_ms));
        history
    }

    pub fn begin(&mut self, host: &HostId, path: &str, options: ScanOptions) {
        self.active.insert(
            host.clone(),
            Request {
                host: host.clone(),
                path: path.to_owned(),
                options,
                started_ms: Utc::now().timestamp_millis(),
            },
        );
    }

    pub fn finish(&mut self, dir: &Path, host: &HostId, outcome: Outcome) -> anyhow::Result<()> {
        let Some(request) = self.active.remove(host) else {
            return Ok(());
        };
        let finished_ms = Utc::now().timestamp_millis();
        self.records.insert(
            0,
            Record {
                request,
                finished_ms,
                outcome,
            },
        );
        let text = serde_yaml_ng::to_string(&self.records[0])?;
        fs::create_dir_all(dir)?;
        for suffix in 0u64.. {
            let path = dir.join(format!("{finished_ms}-{suffix}.yaml"));
            let mut file = match fs::File::create_new(path) {
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                file => file?,
            };
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            break;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_keeps_attempts_and_skips_bad_records() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = History::default();
        let local = HostId::LOCAL;
        let other = HostId::ssh("fixture");
        h.begin(&local, "/", ScanOptions::default());
        h.begin(&other, "/one", ScanOptions::default());
        h.finish(dir.path(), &local, Outcome::Cancelled).unwrap();
        h.finish(dir.path(), &other, Outcome::Failed("denied".into()))
            .unwrap();
        let bad = dir.path().join("old.yaml");
        fs::write(&bad, "[").unwrap();
        let h = History::load(dir.path());
        assert_eq!(h.records.len(), 2);
        assert_eq!(h.unreadable, 1);
        assert_eq!(fs::read_to_string(bad).unwrap(), "[");
        assert!(
            h.records.iter().any(|r| r.request.host == other
                && matches!(&r.outcome, Outcome::Failed(e) if e=="denied"))
        );
        assert!(
            h.records
                .iter()
                .any(|r| r.request.host == local && matches!(r.outcome, Outcome::Cancelled))
        );
    }
}

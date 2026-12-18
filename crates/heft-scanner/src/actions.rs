use heft_core::action::{
    Action, ActionError, ActionOutcome, ActionReport, PathFailure, ProcessSignal, ProcessTarget,
    RemovalMode,
};
use heft_core::safety::{SafetyVerdict, evaluate_path_safety, process_verdict};
use std::{fs, path::Path};
use sysinfo::{Pid, Signal, System};

pub fn execute(action: Action) -> ActionOutcome {
    match action {
        Action::Remove { paths, mode } => {
            let batch = CheckedBatch::prepare(paths)?;
            Ok(batch.remove(mode))
        }
        Action::Signal { target, signal } => signal_process(target, signal),
    }
}

struct CheckedBatch(Vec<String>);

impl CheckedBatch {
    fn prepare(paths: Vec<String>) -> Result<Self, ActionError> {
        if paths.is_empty() {
            return Err(ActionError::EmptySelection);
        }
        let home = dirs::home_dir().ok_or(ActionError::UnknownHome)?;
        let home = home.to_str().ok_or(ActionError::UnknownHome)?;
        for path in &paths {
            if let SafetyVerdict::Protected(reason) = evaluate_path_safety(path, Some(home)) {
                return Err(ActionError::BlockedPath {
                    path: path.clone(),
                    reason,
                });
            }
        }
        Ok(Self(paths))
    }

    fn remove(self, mode: RemovalMode) -> ActionReport {
        let mut removed = Vec::new();
        let mut failures = Vec::new();
        for path in self.0 {
            match remove_entry(Path::new(&path), mode) {
                Ok(()) => removed.push(path),
                Err(diagnostic) => failures.push(PathFailure { path, diagnostic }),
            }
        }
        ActionReport::Removal {
            mode,
            removed,
            failures,
        }
    }
}

fn remove_entry(path: &Path, mode: RemovalMode) -> Result<(), String> {
    match mode {
        RemovalMode::Trash => trash::delete(path).map_err(|error| error.to_string()),
        RemovalMode::Permanent => {
            let meta = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
            if meta.is_dir() {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            }
            .map_err(|error| error.to_string())
        }
    }
}

fn signal_process(target: ProcessTarget, signal: ProcessSignal) -> ActionOutcome {
    let pid = target.pid;
    let id = Pid::from_u32(pid);
    let mut system = System::new().map_err(|_| ActionError::SystemUnavailable)?;
    system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[id]), true);
    let process = system
        .process(id)
        .ok_or(ActionError::ProcessUnavailable { pid })?;
    verify_process(&target, process)?;
    let native = match signal {
        ProcessSignal::Terminate => Signal::Term,
        ProcessSignal::Kill => Signal::Kill,
    };
    if process.kill_with(native) != Some(true) {
        return Err(ActionError::SignalFailed { pid });
    }
    Ok(ActionReport::Signaled { target, signal })
}

fn verify_process(target: &ProcessTarget, process: &sysinfo::Process) -> Result<(), ActionError> {
    let pid = target.pid;
    let name = process.name().to_string_lossy();
    if target.start_time.get() != process.start_time() || target.name != name {
        return Err(ActionError::ProcessChanged { pid });
    }
    let user = process.user_id().map(|user| user.to_string());
    if let SafetyVerdict::Protected(reason) = process_verdict(pid, &name, user.as_deref()) {
        return Err(ActionError::BlockedProcess { pid, reason });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_core::safety::Protection;

    #[test]
    fn test_delete_blocks_protected_path() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("sample");
        fs::write(&target, b"keep").unwrap();
        let ambiguous = dir.path().join(".").join("sample");
        let result = execute(Action::Remove {
            paths: vec![
                target.to_string_lossy().into_owned(),
                ambiguous.to_string_lossy().into_owned(),
            ],
            mode: RemovalMode::Permanent,
        });
        assert!(matches!(
            result,
            Err(ActionError::BlockedPath {
                reason: Protection::AmbiguousPath,
                ..
            })
        ));
        assert_eq!(fs::read(target).unwrap(), b"keep");
    }

    #[test]
    fn test_delete_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("junk.tmp");
        fs::write(&file, b"sample").unwrap();
        let path = file.to_string_lossy().into_owned();
        let missing = dir.path().join("missing").to_string_lossy().into_owned();
        let result = execute(Action::Remove {
            paths: vec![path.clone(), missing.clone()],
            mode: RemovalMode::Permanent,
        });
        let Ok(ActionReport::Removal {
            removed, failures, ..
        }) = result
        else {
            panic!("Expected per-path results")
        };
        assert_eq!(removed, [path]);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].path, missing);
        assert!(!file.exists());
    }
}

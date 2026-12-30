use heft_core::action::{
    Action, ActionError, ActionOutcome, ActionReport, PathFailure, ProcessSignal, ProcessTarget,
    RemovalFailure, RemovalMode, RemovalTarget, TrashedItem,
};
use heft_core::safety::{Protection, SafetyVerdict, path_protection, process_verdict};
use std::{fs, path::Path};

use crate::trash_bin::{move_to_trash, put_back};
use sysinfo::{Pid, Signal, System};

pub fn execute(action: Action) -> ActionOutcome {
    execute_streaming(action, &mut |_| {})
}

pub fn execute_streaming(action: Action, on_removed: &mut dyn FnMut(&str)) -> ActionOutcome {
    match action {
        Action::Remove { targets, mode } => {
            let batch = CheckedBatch::prepare(targets)?;
            Ok(batch.remove(mode, on_removed))
        }
        Action::Restore { items } => restore(items),
        Action::Signal { target, signal } => signal_process(target, signal),
    }
}

struct CheckedBatch(Vec<RemovalTarget>);

impl CheckedBatch {
    fn prepare(targets: Vec<RemovalTarget>) -> Result<Self, ActionError> {
        if targets.is_empty() {
            return Err(ActionError::EmptySelection);
        }
        refuse_protected(targets.iter().map(|target| target.path.as_str()))?;
        Ok(Self(targets))
    }

    fn remove(self, mode: RemovalMode, on_removed: &mut dyn FnMut(&str)) -> ActionReport {
        let mut removed = Vec::new();
        let mut failures = Vec::new();
        let mut trashed = Vec::new();
        for target in self.0 {
            let result = remove_entry(&target, mode);
            let path = target.path;
            match result {
                Ok(item) => {
                    on_removed(&path);
                    removed.push(path);
                    trashed.extend(item);
                }
                Err(diagnostic) => failures.push(PathFailure { path, diagnostic }),
            }
        }
        ActionReport::Removal {
            mode,
            removed,
            failures,
            trashed,
        }
    }
}

#[cfg(unix)]
pub fn system_owned(path: &str) -> Option<Protection> {
    use std::os::unix::fs::MetadataExt;
    const ROOT: u32 = 0;
    let path = Path::new(path);
    let meta = fs::symlink_metadata(path).ok()?;
    let folder = fs::symlink_metadata(path.parent()?).ok()?;
    if meta.is_dir() && meta.dev() != folder.dev() {
        return Some(Protection::MountPoint);
    }
    let is_home = dirs::home_dir().is_some_and(|home| path.starts_with(home));
    (meta.uid() == ROOT && !is_home).then_some(Protection::SystemPath)
}

#[cfg(not(unix))]
pub fn system_owned(_: &str) -> Option<Protection> {
    None
}

fn refuse_protected<'a>(paths: impl Iterator<Item = &'a str>) -> Result<(), ActionError> {
    let home = dirs::home_dir().ok_or(ActionError::UnknownHome)?;
    let home = home.to_str().ok_or(ActionError::UnknownHome)?;
    for path in paths {
        if let Some(reason) = path_protection(path, Some(home)).or_else(|| system_owned(path)) {
            return Err(ActionError::BlockedPath {
                path: path.to_owned(),
                reason,
            });
        }
    }
    Ok(())
}

fn restore(items: Vec<TrashedItem>) -> ActionOutcome {
    if items.is_empty() {
        return Err(ActionError::EmptySelection);
    }
    refuse_protected(items.iter().map(|item| item.path.as_str()))?;
    let mut restored = Vec::new();
    let mut failures = Vec::new();
    for item in items {
        match put_back(&item) {
            Ok(()) => restored.push(item.path),
            Err(diagnostic) => failures.push(PathFailure {
                path: item.path,
                diagnostic,
            }),
        }
    }
    Ok(ActionReport::Restored { restored, failures })
}

fn remove_entry(
    target: &RemovalTarget,
    mode: RemovalMode,
) -> Result<Option<TrashedItem>, RemovalFailure> {
    let path = Path::new(&target.path);
    let canonical = fs::canonicalize(path).map_err(|_| RemovalFailure::Changed)?;
    if canonical.as_os_str() != path.as_os_str() {
        return Err(RemovalFailure::Changed);
    }
    let meta = fs::symlink_metadata(path).map_err(|_| RemovalFailure::Changed)?;
    if heft_core::tree::FileIdentity::observe(&meta) != Some(target.identity) {
        return Err(RemovalFailure::Changed);
    }
    match mode {
        RemovalMode::Trash => move_to_trash(&target.path),
        RemovalMode::Permanent => if meta.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        }
        .map(|()| None)
        .map_err(|error| RemovalFailure::System(error.to_string())),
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
        ProcessSignal::Hangup => Signal::Hangup,
        ProcessSignal::Interrupt => Signal::Interrupt,
        ProcessSignal::Quit => Signal::Quit,
        ProcessSignal::Illegal => Signal::Illegal,
        ProcessSignal::Trap => Signal::Trap,
        ProcessSignal::Abort => Signal::Abort,
        ProcessSignal::Bus => Signal::Bus,
        ProcessSignal::FloatingPointException => Signal::FloatingPointException,
        ProcessSignal::User1 => Signal::User1,
        ProcessSignal::Segv => Signal::Segv,
        ProcessSignal::User2 => Signal::User2,
        ProcessSignal::Pipe => Signal::Pipe,
        ProcessSignal::Alarm => Signal::Alarm,
        ProcessSignal::Child => Signal::Child,
        ProcessSignal::Continue => Signal::Continue,
        ProcessSignal::Stop => Signal::Stop,
        ProcessSignal::TSTP => Signal::TSTP,
        ProcessSignal::TTIN => Signal::TTIN,
        ProcessSignal::TTOU => Signal::TTOU,
        ProcessSignal::Urgent => Signal::Urgent,
        ProcessSignal::XCPU => Signal::XCPU,
        ProcessSignal::XFSZ => Signal::XFSZ,
        ProcessSignal::VirtualAlarm => Signal::VirtualAlarm,
        ProcessSignal::Profiling => Signal::Profiling,
        ProcessSignal::Winch => Signal::Winch,
        ProcessSignal::IO => Signal::IO,
        ProcessSignal::Sys => Signal::Sys,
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
    let parent = process.parent().map(Pid::as_u32);
    if let SafetyVerdict::Protected(reason) = process_verdict(pid, parent, user.as_deref()) {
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
        let identity =
            heft_core::tree::FileIdentity::observe(&fs::metadata(&target).unwrap()).unwrap();
        let ambiguous = dir.path().join(".").join("sample");
        let result = execute(Action::Remove {
            targets: vec![
                RemovalTarget {
                    identity,
                    path: target.to_string_lossy().into_owned(),
                },
                RemovalTarget {
                    identity,
                    path: ambiguous.to_string_lossy().into_owned(),
                },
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
        let identity =
            heft_core::tree::FileIdentity::observe(&fs::metadata(&file).unwrap()).unwrap();
        let path = file.canonicalize().unwrap().to_string_lossy().into_owned();
        let missing = dir.path().join("missing").to_string_lossy().into_owned();
        let result = execute(Action::Remove {
            targets: vec![
                RemovalTarget {
                    identity,
                    path: path.clone(),
                },
                RemovalTarget {
                    identity,
                    path: missing.clone(),
                },
            ],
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

    #[cfg(unix)]
    #[test]
    fn replacement_and_redirected_parent_preserve_the_unapproved_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let parent = root.join("folder");
        let original = root.join("original");
        fs::create_dir(&parent).unwrap();
        let file = parent.join("sample");
        fs::write(&file, b"approved").unwrap();
        let tree =
            crate::scan_disk(&root, &crate::ScanOptions::default(), Default::default()).unwrap();
        let path = file.to_str().unwrap().to_owned();
        let identity = tree.identity_at(&path).unwrap();
        let assert_refused = || {
            let outcome = execute(Action::Remove {
                targets: vec![RemovalTarget {
                    identity,
                    path: path.clone(),
                }],
                mode: RemovalMode::Permanent,
            });
            let Ok(ActionReport::Removal {
                removed, failures, ..
            }) = outcome
            else {
                panic!("expected per-target outcome")
            };
            assert!(removed.is_empty());
            assert!(matches!(
                failures.as_slice(),
                [PathFailure {
                    diagnostic: RemovalFailure::Changed,
                    ..
                }]
            ));
        };
        fs::rename(&parent, &original).unwrap();
        std::os::unix::fs::symlink(&original, &parent).unwrap();
        assert_refused();
        assert!(file.exists(), "followed redirected parent");
        fs::remove_file(&parent).unwrap();
        fs::create_dir(&parent).unwrap();
        fs::write(&file, b"replacement").unwrap();
        assert_refused();
        assert!(file.exists(), "deleted replacement");
    }
}

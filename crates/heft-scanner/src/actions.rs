use heft_core::action::{
    Action, ActionError, ActionOutcome, ActionProgress, ActionReport, FileTarget, PathFailure,
    ProcessSignal, ProcessTarget, RemovalFailure, RemovalMode, TrashedItem,
};
use heft_core::safety::{Protection, SafetyVerdict, path_protection, process_verdict};
use heft_core::tree::FileIdentity;
use std::{fs, io, path::Path};

use crate::placement::{create_folder, rename, transfer};
use crate::trash_bin::{move_to_trash, put_back};
use sysinfo::{Pid, Signal, System};

pub fn execute(action: Action, progress: &ActionProgress) -> ActionOutcome {
    match action {
        Action::Remove { targets, mode } => {
            let batch = CheckedBatch::prepare(targets)?;
            Ok(batch.remove(mode))
        }
        Action::Restore { items } => restore(items),
        Action::Signal { target, signal } => signal_process(target, signal),
        Action::Rename { target, name } => rename(&target, &name),
        Action::CreateFolder { folder, name } => create_folder(&folder, &name),
        Action::Transfer {
            targets,
            folder,
            mode,
        } => transfer(&targets, &folder, mode, progress),
    }
}

struct CheckedBatch(Vec<FileTarget>);

impl CheckedBatch {
    fn prepare(targets: Vec<FileTarget>) -> Result<Self, ActionError> {
        if targets.is_empty() {
            return Err(ActionError::EmptySelection);
        }
        refuse_protected(targets.iter().map(|target| target.path.as_str()))?;
        Ok(Self(targets))
    }

    fn remove(self, mode: RemovalMode) -> ActionReport {
        let mut removed = Vec::new();
        let mut failures = Vec::new();
        let mut trashed = Vec::new();
        for target in self.0 {
            let result = remove_entry(&target, mode);
            let path = target.path;
            match result {
                Ok(item) => {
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

pub(crate) fn refuse_protected<'a>(
    paths: impl Iterator<Item = &'a str>,
) -> Result<(), ActionError> {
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
    target: &FileTarget,
    mode: RemovalMode,
) -> Result<Option<TrashedItem>, RemovalFailure> {
    let path = Path::new(&target.path);
    let meta = checked_metadata(path)?;
    if FileIdentity::observe(&meta) != Some(target.identity) {
        return Err(RemovalFailure::Changed);
    }
    match mode {
        RemovalMode::Trash => move_to_trash(&target.path),
        RemovalMode::Permanent if meta.is_dir() => {
            remove_folder(target, |path| fs::remove_dir_all(path))?;
            Ok(None)
        }
        RemovalMode::Permanent => fs::remove_file(path).map(|()| None).map_err(system_failure),
    }
}

fn checked_metadata(path: &Path) -> Result<fs::Metadata, RemovalFailure> {
    let diagnostic = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => RemovalFailure::Changed,
        _ => system_failure(error),
    };
    let canonical = fs::canonicalize(path).map_err(diagnostic)?;
    if canonical.as_os_str() != path.as_os_str() {
        return Err(RemovalFailure::Changed);
    }
    fs::symlink_metadata(path).map_err(diagnostic)
}

fn system_failure(error: io::Error) -> RemovalFailure {
    RemovalFailure::System(error.to_string())
}

fn remove_folder(
    target: &FileTarget,
    mut remove: impl FnMut(&Path) -> io::Result<()>,
) -> Result<(), RemovalFailure> {
    let path = Path::new(&target.path);
    #[cfg(unix)]
    let pinned = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
            .map_err(system_failure)?
    };
    #[cfg(unix)]
    if FileIdentity::observe(&pinned.metadata().map_err(system_failure)?) != Some(target.identity) {
        return Err(RemovalFailure::Changed);
    }
    match remove(path) {
        Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => {
            let current = checked_metadata(path)?;
            if !current.is_dir()
                || !FileIdentity::observe(&current).is_some_and(|id| id.same_file(target.identity))
            {
                return Err(RemovalFailure::Changed);
            }
            remove(path).map_err(system_failure)
        }
        result => result.map_err(system_failure),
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

    fn execute(action: Action) -> ActionOutcome {
        super::execute(action, &ActionProgress::new())
    }

    fn folder_target(path: &Path) -> FileTarget {
        FileTarget {
            path: path.to_str().unwrap().to_owned(),
            identity: FileIdentity::observe(&fs::symlink_metadata(path).unwrap()).unwrap(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn permanent_removal_unlinks_nested_links_without_following_them() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let folder = root.join("selected");
        let nested = folder.join("nested");
        let outside = root.join("outside");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), b"safe").unwrap();
        fs::write(nested.join(".hidden"), b"data").unwrap();
        symlink(&outside, nested.join("link")).unwrap();
        symlink(&folder, nested.join("cycle")).unwrap();
        symlink(root.join("missing"), nested.join("dangling")).unwrap();
        let target = folder_target(&folder);
        let result = execute(Action::Remove {
            targets: vec![target.clone()],
            mode: RemovalMode::Permanent,
        })
        .unwrap();
        let ActionReport::Removal {
            removed, failures, ..
        } = result
        else {
            panic!()
        };
        assert_eq!(removed, [target.path]);
        assert!(failures.is_empty());
        assert!(!folder.try_exists().unwrap());
        assert_eq!(fs::read(outside.join("keep")).unwrap(), b"safe");
    }

    #[test]
    fn partial_folder_removal_retries_on_not_empty() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap().join("selected");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("first"), b"").unwrap();
        fs::write(folder.join("remaining"), b"").unwrap();
        let mut attempts = 0;
        remove_folder(&folder_target(&folder), |path| {
            attempts += 1;
            if attempts == 1 {
                fs::remove_file(path.join("first"))?;
                fs::remove_dir(path)
            } else {
                fs::remove_dir_all(path)
            }
        })
        .unwrap();
        assert_eq!(attempts, 2);
        assert!(!folder.try_exists().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn retry_refuses_a_replacement_or_redirected_folder() {
        for redirect in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let folder = root.join("selected");
            let moved = root.join("moved");
            fs::create_dir(&folder).unwrap();
            let result = remove_folder(&folder_target(&folder), |path| {
                fs::rename(path, &moved)?;
                if redirect {
                    std::os::unix::fs::symlink(&moved, path)?;
                } else {
                    fs::create_dir(path)?;
                }
                fs::write(path.join("keep"), b"safe")?;
                Err(io::ErrorKind::DirectoryNotEmpty.into())
            });
            assert_eq!(result, Err(RemovalFailure::Changed));
            assert_eq!(fs::read(folder.join("keep")).unwrap(), b"safe");
        }
    }

    #[test]
    fn folder_errors_are_bounded_and_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap().join("selected");
        fs::create_dir(&folder).unwrap();
        let target = folder_target(&folder);
        for (kind, limit) in [
            (io::ErrorKind::PermissionDenied, 1),
            (io::ErrorKind::DirectoryNotEmpty, 2),
        ] {
            let mut attempts = 0;
            let result = remove_folder(&target, |_| {
                attempts += 1;
                Err(kind.into())
            });
            assert_eq!(result, Err(system_failure(kind.into())));
            assert_eq!(attempts, limit);
        }
    }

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
                FileTarget {
                    identity,
                    path: target.to_string_lossy().into_owned(),
                },
                FileTarget {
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
                FileTarget {
                    identity,
                    path: path.clone(),
                },
                FileTarget {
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
                targets: vec![FileTarget {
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

use crate::disk::{allocated_bytes, file_time, meta_mtime};
use heft_core::format::expand_home;
use heft_core::listing::{Entry, EntryKind, ListOutcome, ListTarget};
use heft_core::tree::FileIdentity;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;
use std::{fs, io};

fn at_home(path: &str) -> String {
    match dirs::home_dir() {
        Some(home) if path.starts_with('~') => expand_home(path, &home.to_string_lossy()),
        _ => path.to_owned(),
    }
}

pub fn list(target: &ListTarget) -> ListOutcome {
    match target {
        ListTarget::Folder(folder) => Ok(fs::read_dir(at_home(folder))?
            .flatten()
            .filter_map(|item| describe(&item.path()))
            .collect()),
        ListTarget::Paths(paths) => Ok(paths
            .iter()
            .filter_map(|path| describe(Path::new(&at_home(path))))
            .collect()),
    }
}

pub fn visit_children_and_collect_link_targets(
    folder: &Path,
    mut visit: impl FnMut(OsString, fs::FileType),
) -> io::Result<BTreeSet<OsString>> {
    if folder.canonicalize()?.as_os_str() != folder.as_os_str() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut linked = BTreeSet::new();
    for item in fs::read_dir(folder)? {
        let item = item?;
        let kind = item.file_type()?;
        if kind.is_symlink() {
            let resolved = item.path().canonicalize()?;
            if let Ok(relative) = resolved.strip_prefix(folder)
                && let Some(child) = relative.iter().next()
            {
                linked.insert(child.to_owned());
            }
        }
        visit(item.file_name(), kind);
    }
    Ok(linked)
}

fn describe(path: &Path) -> Option<Entry> {
    let meta = fs::symlink_metadata(path).ok()?;
    let kind = if meta.is_symlink() {
        EntryKind::Link {
            to_folder: fs::metadata(path).is_ok_and(|target| target.is_dir()),
        }
    } else if meta.is_dir() {
        EntryKind::Folder
    } else if meta.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    };
    Some(Entry {
        name: path.file_name()?.to_string_lossy().into_owned(),
        path: path.to_string_lossy().into_owned(),
        kind,
        bytes: if kind == EntryKind::File {
            allocated_bytes(&meta)
        } else {
            0
        },
        modified: meta_mtime(&meta),
        created: file_time(meta.created()),
        accessed: file_time(meta.accessed()),
        identity: FileIdentity::observe_or_link(&meta),
    })
}

#[cfg(any(target_os = "macos", test))]
fn spotlight_time(output: &[u8]) -> Option<i64> {
    let value = std::str::from_utf8(output).ok()?.trim();
    let time = chrono::DateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S %z")
        .ok()?
        .timestamp();
    (time > 0).then_some(time)
}

#[cfg(target_os = "macos")]
pub fn last_opened(entry: &Entry) -> Option<i64> {
    let path = Path::new(&entry.path);
    if !path.is_absolute() || !matches!(entry.kind, EntryKind::File | EntryKind::Folder) {
        return None;
    }
    let expected = entry.identity?;
    let current = || FileIdentity::observe(&fs::symlink_metadata(path).ok()?);
    if current() != Some(expected) {
        return None;
    }
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let mut child = Command::new("/usr/bin/mdls")
        .args(["-raw", "-name", "kMDItemLastUsedDate"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if start.elapsed() < Duration::from_secs(3) => {
                std::thread::sleep(Duration::from_millis(40))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    if current() != Some(expected) {
        return None;
    }
    let mut output = Vec::new();
    child
        .stdout
        .take()?
        .take(128)
        .read_to_end(&mut output)
        .ok()?;
    spotlight_time(&output)
}

#[cfg(not(target_os = "macos"))]
pub fn last_opened(_: &Entry) -> Option<i64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_core::listing::ListError;

    #[test]
    fn a_folder_lists_its_entries_without_a_scan() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        fs::create_dir(root.join("folder")).unwrap();
        fs::write(root.join(".hidden"), b"x").unwrap();
        fs::write(root.join("file"), vec![1u8; 9000]).unwrap();
        let path = root.to_string_lossy().into_owned();
        let mut entries = list(&ListTarget::Folder(path.clone())).unwrap();
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let found: Vec<_> = entries.iter().map(|e| (e.name.as_str(), e.kind)).collect();
        assert_eq!(
            found,
            [
                (".hidden", EntryKind::File),
                ("file", EntryKind::File),
                ("folder", EntryKind::Folder)
            ]
        );
        assert!(entries[0].is_hidden() && entries[1].bytes >= 9000);

        let some = ListTarget::Paths(vec![format!("{path}/file"), format!("{path}/gone")]);
        assert_eq!(list(&some).unwrap().len(), 1);
        let list_of = |name: &str| list(&ListTarget::Folder(format!("{path}/{name}")));
        assert_eq!(list_of("gone"), Err(ListError::NotFound));
        assert_eq!(list_of("file"), Err(ListError::NotAFolder));
    }

    #[cfg(unix)]
    #[test]
    fn links_say_where_they_lead_and_blocked_folders_say_so() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let folder = root.join("folder");
        fs::create_dir(&folder).unwrap();
        symlink(&folder, root.join("to-folder")).unwrap();
        symlink(root.join("gone"), root.join("broken")).unwrap();
        let path = root.to_string_lossy().into_owned();
        let kind_of = |name: &str| {
            let paths = ListTarget::Paths(vec![format!("{path}/{name}")]);
            list(&paths).unwrap()[0].kind
        };
        assert_eq!(kind_of("to-folder"), EntryKind::Link { to_folder: true });
        assert_eq!(kind_of("broken"), EntryKind::Link { to_folder: false });

        fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
        let blocked = list(&ListTarget::Folder(format!("{path}/folder")));
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(blocked, Err(ListError::Denied)) || blocked == Ok(Vec::new()));
    }

    #[test]
    fn item_dates_keep_folder_mtime_separate_from_child_changes() {
        use std::time::{Duration, UNIX_EPOCH};
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("parent");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("child");
        fs::write(&file, b"first").unwrap();
        let old = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        let newer = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        fs::File::open(&folder).unwrap().set_modified(old).unwrap();
        fs::write(&file, b"updated").unwrap();
        fs::File::open(&file)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(newer).set_accessed(old))
            .unwrap();
        let parent = describe(&folder).unwrap();
        let child = describe(&file).unwrap();
        assert_eq!(parent.modified, 1_600_000_000);
        assert_eq!(child.modified, 1_700_000_000);
        assert_eq!(child.accessed, Some(1_600_000_000));
        assert_eq!(
            child.created,
            file_time(fs::metadata(file).unwrap().created())
        );
        assert_eq!(file_time(Err(std::io::ErrorKind::Unsupported.into())), None);
        assert_eq!(file_time(Ok(UNIX_EPOCH)), None);
        assert_eq!(
            file_time(Ok(UNIX_EPOCH - Duration::from_millis(2500))),
            Some(-3)
        );
    }

    #[test]
    fn item_dates_spotlight_preserves_old_values_and_rejects_missing_data() {
        assert_eq!(
            spotlight_time(b"2000-01-01 00:00:00 +0000"),
            Some(946684800)
        );
        assert_eq!(
            spotlight_time(b"1999-12-31 19:00:00 -0500\n"),
            Some(946684800)
        );
        for missing in [
            "",
            "(null)",
            "not found",
            "1970-01-01 00:00:00 +0000",
            "2026-07-15",
        ] {
            assert_eq!(spotlight_time(missing.as_bytes()), None);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn item_dates_spotlight_refuses_a_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("example");
        fs::write(&file, b"original").unwrap();
        let entry = describe(&file).unwrap();
        fs::rename(&file, dir.path().join("saved")).unwrap();
        fs::write(&file, b"replacement").unwrap();
        assert_eq!(last_opened(&entry), None);
    }
}

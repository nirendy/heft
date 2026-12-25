use crate::disk::{allocated_bytes, meta_mtime};
use heft_core::format::expand_home;
use heft_core::listing::{Entry, EntryKind, ListOutcome, ListTarget};
use heft_core::tree::FileIdentity;
use std::fs;
use std::path::Path;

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
        identity: FileIdentity::observe(&meta),
    })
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
}

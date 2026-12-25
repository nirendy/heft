use heft_core::action::{RemovalFailure, TrashedItem};
#[cfg(target_os = "macos")]
use heft_core::tree::FileIdentity;
use std::io;
use std::path::Path;

#[cfg(target_os = "macos")]
pub fn move_to_trash(path: &str) -> Result<Option<TrashedItem>, RemovalFailure> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let mut moved_to = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut moved_to))
        .map_err(|error| RemovalFailure::System(error.localizedDescription().to_string()))?;
    let Some(trashed_as) = moved_to.and_then(|url| url.path()) else {
        return Ok(None);
    };
    let trashed_as = trashed_as.to_string();
    let identity = std::fs::symlink_metadata(&trashed_as)
        .ok()
        .and_then(|meta| FileIdentity::observe(&meta));
    Ok(identity.map(|identity| TrashedItem {
        path: path.to_owned(),
        trashed_as,
        identity,
    }))
}

#[cfg(not(target_os = "macos"))]
pub fn move_to_trash(path: &str) -> Result<Option<TrashedItem>, RemovalFailure> {
    trash::delete(path)
        .map(|()| None)
        .map_err(|error| RemovalFailure::System(error.to_string()))
}

pub fn put_back(item: &TrashedItem) -> Result<(), RemovalFailure> {
    let system = |error: io::Error| RemovalFailure::System(error.to_string());
    let trashed = std::fs::symlink_metadata(&item.trashed_as);
    let is_same = trashed
        .ok()
        .and_then(|meta| heft_core::tree::FileIdentity::observe(&meta))
        .is_some_and(|identity| identity.same_file(item.identity));
    if !is_same {
        return Err(RemovalFailure::Changed);
    }
    let folder = Path::new(&item.path)
        .parent()
        .ok_or(RemovalFailure::Changed)?;
    if folder.canonicalize().map_err(system)? != folder {
        return Err(RemovalFailure::Changed);
    }
    rename_to_free_path(&item.trashed_as, &item.path).map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => RemovalFailure::Occupied,
        _ => system(error),
    })
}

#[cfg(target_os = "macos")]
fn rename_to_free_path(from: &str, to: &str) -> io::Result<()> {
    let from = std::ffi::CString::new(from)?;
    let to = std::ffi::CString::new(to)?;
    let status = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
fn rename_to_free_path(_: &str, _: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn putting_back_never_overwrites_and_checks_the_item() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        fs::write(bin.join("notes"), b"mine").unwrap();
        let meta = fs::symlink_metadata(bin.join("notes")).unwrap();
        let at = |path: &Path| path.to_str().unwrap().to_owned();
        let item = TrashedItem {
            path: at(&root.join("notes")),
            trashed_as: at(&bin.join("notes")),
            identity: FileIdentity::observe(&meta).unwrap(),
        };

        fs::write(&item.path, b"newer").unwrap();
        assert!(matches!(put_back(&item), Err(RemovalFailure::Occupied)));
        assert_eq!(fs::read(&item.path).unwrap(), b"newer");
        fs::remove_file(&item.path).unwrap();

        put_back(&item).unwrap();
        assert_eq!(fs::read(&item.path).unwrap(), b"mine");
        assert!(!bin.join("notes").exists());

        fs::write(&item.trashed_as, b"someone else").unwrap();
        fs::remove_file(&item.path).unwrap();
        assert!(matches!(put_back(&item), Err(RemovalFailure::Changed)));
        assert!(!Path::new(&item.path).exists());
    }
}

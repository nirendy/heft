use heft_core::tree::FileIdentity;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const RENAMING_PREFIX: &str = ".heft-renaming";

#[cfg(target_os = "macos")]
pub(crate) fn rename_exclusively(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    let status = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
fn rename_exclusively(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    let status = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn rename_exclusively(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) fn rename_to_free_path(from: &Path, to: &Path) -> io::Result<()> {
    let result = match rename_exclusively(from, to) {
        Err(error) if lacks_exclusive_rename(&error) => rename_over_placeholder(from, to),
        result => result,
    };
    match result {
        Err(error) if is_occupied(&error) && is_same_entry(from, to)? => respell(from, to),
        result => result,
    }
}

fn respell(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)?;
    let folder = to.parent().unwrap_or(to);
    for entry in fs::read_dir(folder)? {
        if Some(entry?.file_name().as_os_str()) == to.file_name() {
            return Ok(());
        }
    }
    respell_in_two_steps(from, to)
}

fn respell_in_two_steps(from: &Path, to: &Path) -> io::Result<()> {
    let between = spare_path(to, RENAMING_PREFIX);
    rename_exclusively(from, &between)?;
    rename_exclusively(&between, to).inspect_err(|_| {
        let _ = rename_exclusively(&between, from);
    })
}

pub(crate) fn spare_path(beside: &Path, prefix: &str) -> PathBuf {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    let process = std::process::id();
    beside.with_file_name(format!("{prefix}-{process}-{now}-{count}"))
}

pub(crate) fn is_occupied(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::AlreadyExists | io::ErrorKind::DirectoryNotEmpty
    )
}

fn lacks_exclusive_rename(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
    )
}

fn identity(path: &Path) -> io::Result<Option<FileIdentity>> {
    fs::symlink_metadata(path).map(|meta| FileIdentity::observe_or_link(&meta))
}

pub(crate) fn is_same_entry(from: &Path, to: &Path) -> io::Result<bool> {
    let (Some(source), Some(found)) = (identity(from)?, identity(to)?) else {
        return Ok(false);
    };
    if from.parent() != to.parent() || !source.same_file(found) {
        return Ok(false);
    }
    let mut names = 0;
    for entry in fs::read_dir(from.parent().unwrap_or(from))? {
        let other = identity(&entry?.path()).ok().flatten();
        names += usize::from(other.is_some_and(|other| other.same_file(source)));
    }
    Ok(names == 1)
}

fn rename_over_placeholder(from: &Path, to: &Path) -> io::Result<()> {
    let is_folder = fs::symlink_metadata(from)?.is_dir();
    if is_folder {
        fs::create_dir(to)?;
    } else {
        File::create_new(to)?;
    }
    let placeholder = identity(to)?;
    let is_untouched = || identity(to).is_ok_and(|now| now == placeholder);
    let result = if is_untouched() {
        fs::rename(from, to)
    } else {
        Err(io::ErrorKind::AlreadyExists.into())
    };
    if result.is_err() && is_untouched() {
        if is_folder {
            fs::remove_dir(to)?;
        } else {
            fs::remove_file(to)?;
        }
    }
    result
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    type Rename = fn(&Path, &Path) -> io::Result<()>;

    #[test]
    fn both_ways_to_rename_keep_whatever_is_already_there() {
        for rename in [rename_to_free_path as Rename, rename_over_placeholder] {
            let dir = tempfile::tempdir().unwrap();
            let at = |name: &str| dir.path().join(name);
            fs::write(at("file"), b"mine").unwrap();
            fs::create_dir(at("folder")).unwrap();
            fs::write(at("folder/inside"), b"mine").unwrap();
            fs::write(at("taken"), b"theirs").unwrap();
            fs::create_dir(at("empty")).unwrap();
            std::os::unix::fs::symlink(at("gone"), at("broken")).unwrap();
            for from in ["file", "folder"] {
                for to in ["taken", "empty", "broken"] {
                    let error = rename(&at(from), &at(to)).unwrap_err();
                    assert!(is_occupied(&error), "{from} to {to}: {error}");
                }
            }
            assert_eq!(fs::read(at("taken")).unwrap(), b"theirs");
            assert_eq!(fs::read_dir(at("empty")).unwrap().count(), 0);
            assert_eq!(fs::read_link(at("broken")).unwrap(), at("gone"));

            rename(&at("file"), &at("new file")).unwrap();
            rename(&at("folder"), &at("new folder")).unwrap();
            rename(&at("broken"), &at("new link")).unwrap();
            assert_eq!(fs::read(at("new file")).unwrap(), b"mine");
            assert_eq!(fs::read(at("new folder/inside")).unwrap(), b"mine");
            assert_eq!(fs::read_link(at("new link")).unwrap(), at("gone"));
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 5);

            rename(&at("missing"), &at("never")).unwrap_err();
            assert!(!at("never").exists());
        }
    }

    #[test]
    fn a_hard_link_is_another_item_and_not_another_spelling() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("Note"), dir.path().join("note 2"));
        fs::write(&first, b"shared").unwrap();
        fs::hard_link(&first, &second).unwrap();
        assert!(!is_same_entry(&first, &second).unwrap());
        assert!(is_occupied(
            &rename_to_free_path(&first, &second).unwrap_err()
        ));
        assert!(first.exists() && second.exists());
        fs::remove_file(&second).unwrap();
        assert!(is_same_entry(&first, &first).unwrap());
    }

    #[test]
    fn respelling_in_two_steps_ends_at_the_new_name_or_back_at_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::write(at("notes"), b"mine").unwrap();
        respell_in_two_steps(&at("notes"), &at("Notes")).unwrap();
        fs::write(at("taken"), b"theirs").unwrap();
        respell_in_two_steps(&at("Notes"), &at("taken")).unwrap_err();
        assert_eq!(fs::read(at("Notes")).unwrap(), b"mine");
        assert_eq!(fs::read(at("taken")).unwrap(), b"theirs");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_the_case_of_a_name_can_change() {
        let dir = tempfile::tempdir().unwrap();
        let names = || {
            let entries = fs::read_dir(dir.path()).unwrap();
            let mut names: Vec<_> = entries.map(|entry| entry.unwrap().file_name()).collect();
            names.sort();
            names
        };
        fs::write(dir.path().join("notes"), b"mine").unwrap();
        fs::create_dir(dir.path().join("Photos")).unwrap();
        for (from, to) in [("notes", "Notes"), ("Photos", "photos")] {
            rename_to_free_path(&dir.path().join(from), &dir.path().join(to)).unwrap();
        }
        assert_eq!(names(), ["Notes", "photos"]);
        assert_eq!(fs::read(dir.path().join("Notes")).unwrap(), b"mine");
    }
}

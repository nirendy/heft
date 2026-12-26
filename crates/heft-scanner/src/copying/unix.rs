use super::{At, Stop, Unfinished, stop_if_cancelled};
use crate::free_path::{rename_to_free_path, spare_path};
use heft_core::action::{ActionProgress, PlacementProblem, TransferMode};
use heft_core::tree::FileIdentity;
use std::collections::HashMap;
use std::fs::{self, DirBuilder, File, FileTimes, Metadata, OpenOptions, Permissions};
use std::io::{self, Read};
use std::os::unix::fs::{
    DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, fchown, lchown, symlink,
};
use std::path::{Path, PathBuf};

const CHUNK: u64 = 8 * 1024 * 1024;
const PARTIAL_PREFIX: &str = ".heft-partial";

pub(crate) fn copy_to_free_path(
    source: &Path,
    target: &Path,
    mode: TransferMode,
    progress: &ActionProgress,
) -> Result<Originals, Unfinished> {
    let partial = spare_path(target, PARTIAL_PREFIX);
    let mut copier = Copier {
        progress,
        mode,
        links: HashMap::new(),
        originals: Vec::new(),
    };
    let copied = copier.copy(source, &partial).and_then(|()| {
        stop_if_cancelled(progress)?;
        rename_to_free_path(&partial, target).at(target)
    });
    copied.map_err(|stop| Unfinished {
        stop,
        partial: discard(&partial).is_err().then_some(partial),
    })?;
    Ok(Originals(copier.originals))
}

fn flush(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let Err(error) = file.sync_all() else {
        return Ok(());
    };
    let is_unsupported = matches!(
        error.kind(),
        io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
    );
    if is_unsupported || unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
        Ok(())
    } else {
        Err(error)
    }
}

fn discard(partial: &Path) -> io::Result<()> {
    let meta = match fs::symlink_metadata(partial) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        meta => meta?,
    };
    if !meta.is_dir() {
        return fs::remove_file(partial);
    }
    let mut folders = vec![partial.to_owned()];
    while let Some(folder) = folders.pop() {
        fs::set_permissions(&folder, Permissions::from_mode(0o700))?;
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    fs::remove_dir_all(partial)
}

enum Step {
    Copy {
        from: PathBuf,
        to: PathBuf,
    },
    Finish {
        from: PathBuf,
        to: PathBuf,
        meta: Metadata,
    },
}

struct Copier<'a> {
    progress: &'a ActionProgress,
    mode: TransferMode,
    links: HashMap<FileIdentity, PathBuf>,
    originals: Vec<Original>,
}

impl Copier<'_> {
    fn copy(&mut self, source: &Path, partial: &Path) -> Result<(), Stop> {
        let mut steps = vec![Step::Copy {
            from: source.to_owned(),
            to: partial.to_owned(),
        }];
        while let Some(step) = steps.pop() {
            stop_if_cancelled(self.progress)?;
            let (from, to) = match step {
                Step::Copy { from, to } => (from, to),
                Step::Finish { from, to, meta } => {
                    let source = open(&from).at(&from)?;
                    let target = File::open(&to).at(&to)?;
                    self.finish(&source, &target, &meta);
                    if self.mode == TransferMode::Move {
                        flush(&target).at(&to)?;
                    }
                    continue;
                }
            };
            let meta = fs::symlink_metadata(&from).at(&from)?;
            if self.mode == TransferMode::Move {
                self.originals.push(Original::of(&from, &meta));
            }
            if meta.is_dir() {
                DirBuilder::new().mode(0o700).create(&to).at(&to)?;
                let listed = fs::read_dir(&from).at(&from)?;
                steps.push(Step::Finish {
                    from: from.clone(),
                    to: to.clone(),
                    meta,
                });
                for entry in listed {
                    let entry = entry.at(&from)?;
                    steps.push(Step::Copy {
                        from: entry.path(),
                        to: to.join(entry.file_name()),
                    });
                }
            } else if meta.is_symlink() {
                let leads_to = fs::read_link(&from).at(&from)?;
                symlink(leads_to, &to).at(&to)?;
                if self.mode == TransferMode::Move {
                    let _ = lchown(&to, Some(meta.uid()), Some(meta.gid()));
                }
            } else if meta.is_file() {
                self.copy_file(&from, &to, &meta)?;
            } else {
                return Err(Stop::at(&from, PlacementProblem::SpecialFile));
            }
        }
        Ok(())
    }

    fn copy_file(&mut self, from: &Path, to: &Path, meta: &Metadata) -> Result<(), Stop> {
        let identity = FileIdentity::observe(meta);
        let shared = identity.filter(|_| meta.nlink() > 1);
        if let Some(copied) = shared.and_then(|identity| self.links.get(&identity))
            && fs::hard_link(copied, to).is_ok()
        {
            self.progress.add_file();
            self.progress.add_bytes(meta.len());
            return Ok(());
        }
        let source = open(from).at(from)?;
        let unchanged = || {
            let now = source.metadata().at(from)?;
            if FileIdentity::observe(&now) == identity {
                Ok(())
            } else {
                Err(Stop::at(from, PlacementProblem::Changed))
            }
        };
        unchanged()?;
        let target = match clone_file(&source, to) {
            Some(target) => {
                self.progress.add_bytes(meta.len());
                target
            }
            None => self.copy_bytes(from, &source, to)?,
        };
        unchanged()?;
        self.finish(&source, &target, meta);
        if self.mode == TransferMode::Move {
            flush(&target).at(to)?;
        }
        if let Some(identity) = shared {
            self.links.insert(identity, to.to_owned());
        }
        self.progress.add_file();
        Ok(())
    }

    fn copy_bytes(&self, from: &Path, source: &File, to: &Path) -> Result<File, Stop> {
        let mut target = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(to)
            .at(to)?;
        loop {
            stop_if_cancelled(self.progress)?;
            match io::copy(&mut source.take(CHUNK), &mut target).at(from)? {
                0 => return Ok(target),
                bytes => self.progress.add_bytes(bytes),
            }
        }
    }

    fn finish(&self, source: &File, target: &File, meta: &Metadata) {
        copy_attributes(source, target);
        let same_owner = self.mode == TransferMode::Move
            && fchown(target, Some(meta.uid()), Some(meta.gid())).is_ok();
        let kept = if same_owner { 0o7777 } else { 0o777 };
        let _ = target.set_permissions(Permissions::from_mode(meta.mode() & kept));
        if let (Ok(modified), Ok(accessed)) = (meta.modified(), meta.accessed()) {
            let times = FileTimes::new().set_modified(modified);
            let _ = target.set_times(times.set_accessed(accessed));
        }
    }
}

fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(target_os = "macos")]
fn clone_file(source: &File, to: &Path) -> Option<File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(to.as_os_str().as_bytes()).ok()?;
    let status =
        unsafe { libc::fclonefileat(source.as_raw_fd(), libc::AT_FDCWD, name.as_ptr(), 0) };
    if status != 0 {
        return None;
    }
    let target = File::open(to).ok()?;
    unsafe { libc::fchflags(target.as_raw_fd(), 0) };
    Some(target)
}

#[cfg(not(target_os = "macos"))]
fn clone_file(_: &File, _: &Path) -> Option<File> {
    None
}

#[cfg(target_os = "macos")]
fn copy_attributes(source: &File, target: &File) {
    use std::os::fd::AsRawFd;
    unsafe {
        libc::fcopyfile(
            source.as_raw_fd(),
            target.as_raw_fd(),
            std::ptr::null_mut(),
            libc::COPYFILE_XATTR,
        )
    };
}

#[cfg(target_os = "linux")]
fn copy_attributes(source: &File, target: &File) {
    use std::os::fd::AsRawFd;
    let (from, to) = (source.as_raw_fd(), target.as_raw_fd());
    let names = read_sized(|buffer, size| unsafe { libc::flistxattr(from, buffer.cast(), size) })
        .unwrap_or_default();
    for name in names.split_inclusive(|&byte| byte == 0) {
        let Ok(name) = std::ffi::CStr::from_bytes_with_nul(name) else {
            continue;
        };
        let bytes = name.to_bytes();
        if !bytes.starts_with(b"user.") && !bytes.starts_with(b"system.posix_acl_") {
            continue;
        }
        let value = read_sized(|buffer, size| unsafe {
            libc::fgetxattr(from, name.as_ptr(), buffer.cast(), size)
        });
        if let Some(value) = value {
            unsafe { libc::fsetxattr(to, name.as_ptr(), value.as_ptr().cast(), value.len(), 0) };
        }
    }
}

#[cfg(target_os = "linux")]
fn read_sized(read: impl Fn(*mut u8, usize) -> libc::ssize_t) -> Option<Vec<u8>> {
    let size = usize::try_from(read(std::ptr::null_mut(), 0)).ok()?;
    let mut buffer = vec![0; size];
    let filled = usize::try_from(read(buffer.as_mut_ptr(), size)).ok()?;
    buffer.truncate(filled);
    Some(buffer)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn copy_attributes(_: &File, _: &File) {}

struct Original {
    path: PathBuf,
    identity: Option<FileIdentity>,
    is_folder: bool,
    written: Option<(i64, i64, u64)>,
}

impl Original {
    fn of(path: &Path, meta: &Metadata) -> Self {
        let is_shared = meta.is_file() && meta.nlink() > 1;
        Self {
            path: path.to_owned(),
            identity: FileIdentity::observe_or_link(meta),
            is_folder: meta.is_dir(),
            written: is_shared.then(|| (meta.mtime(), meta.mtime_nsec(), meta.len())),
        }
    }

    fn is_unchanged(&self) -> bool {
        let Ok(meta) = fs::symlink_metadata(&self.path) else {
            return false;
        };
        let now = Self::of(&self.path, &meta);
        let same_file = self
            .identity
            .zip(now.identity)
            .is_some_and(|(before, now)| before.same_file(now));
        let written = (meta.mtime(), meta.mtime_nsec(), meta.len());
        same_file
            && (self.is_folder || self.identity == now.identity || self.written == Some(written))
    }
}

#[derive(Default)]
pub(crate) struct Originals(Vec<Original>);

impl Originals {
    pub(crate) fn remove(self, copied_into: &Path) -> Option<PathBuf> {
        if File::open(copied_into).and_then(|dir| flush(&dir)).is_err() {
            return self.0.into_iter().next().map(|original| original.path);
        }
        let mut left = None;
        for original in self.0.into_iter().rev() {
            let path = &original.path;
            let removed = original.is_unchanged()
                && if original.is_folder {
                    fs::remove_dir(path).is_ok()
                } else {
                    fs::remove_file(path).is_ok()
                };
            if !removed && left.is_none() {
                left = Some(original.path);
            }
        }
        left
    }
}

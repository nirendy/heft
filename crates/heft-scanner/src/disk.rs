use heft_core::tree::{DiskTree, FileIdentity, NodeId, NodeKind};
use parking_lot::{Mutex, RwLock};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ScanOptions {
    pub max_depth: usize,
    pub include_hidden: bool,
    pub same_filesystem: bool,
    pub skip_cloud_storage: bool,
    pub exclude_names: Vec<String>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            max_depth: 64,
            include_hidden: true,
            same_filesystem: true,
            skip_cloud_storage: true,
            exclude_names: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub struct ScanProgress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub dirs: AtomicU64,
    pub unreadable: AtomicU64,
    pub unreadable_examples: Mutex<Vec<String>>,
    pub cancel: AtomicBool,
    pub current_path: RwLock<String>,
}

impl ScanProgress {
    fn note_unreadable(&self, path: &Path) {
        if self.unreadable.fetch_add(1, Ordering::Relaxed) < 8 {
            self.unreadable_examples
                .lock()
                .push(path.to_string_lossy().into_owned());
        }
    }
}

impl Default for ScanProgress {
    fn default() -> Self {
        Self {
            files: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            dirs: AtomicU64::new(0),
            unreadable: AtomicU64::new(0),
            unreadable_examples: Mutex::default(),
            cancel: AtomicBool::new(false),
            current_path: RwLock::new(String::new()),
        }
    }
}

#[derive(Debug, Clone)]
struct DirEntryNode {
    name: String,
    kind: NodeKind,
    logical_size: u64,
    allocated_size: u64,
    file_count: u64,
    mtime: i64,
    identity: Option<FileIdentity>,
    children: Vec<DirEntryNode>,
}

struct LiveStreamState {
    tree: DiskTree,
    top_ids: HashMap<String, NodeId>,
    next_preview: Option<Instant>,
}

const PARTIAL_EMIT_INTERVAL: Duration = Duration::from_millis(150);
const PREVIEW_COST_SHARE: u32 = 10;
const COMPACT_PARTIAL_MAX_NODES: usize = 20_000;
const UNIX_BLOCK_SIZE_BYTES: u64 = 512;
#[cfg(target_os = "macos")]
const MACOS_SF_DATALESS_FLAG: u32 = 0x4000_0000;

const DATA_VOLUME: &str = "/System/Volumes/Data";

static FIRMLINK_ALIASES: LazyLock<HashSet<PathBuf>> = LazyLock::new(|| {
    fs::read_to_string("/usr/share/firmlinks")
        .map(|table| firmlink_aliases(&table))
        .unwrap_or_default()
});

fn firmlink_aliases(table: &str) -> HashSet<PathBuf> {
    table
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(_, target)| Path::new(DATA_VOLUME).join(target.trim()))
        .collect()
}

#[derive(Clone, Copy)]
struct Boundary {
    device: Option<u64>,
    skip_aliases: bool,
}

impl LiveStreamState {
    fn add(&mut self, top_name: &str, children: Vec<DirEntryNode>) {
        if let Some(&parent) = self.top_ids.get(top_name) {
            for child in children {
                insert_into_tree(&mut self.tree, parent, child);
            }
        }
    }

    fn maybe_emit<F: Fn(DiskTree)>(&mut self, on_partial: &F) {
        let started = Instant::now();
        if self.next_preview.is_some_and(|due| started >= due) {
            self.tree.finalize_sizes();
            on_partial(self.tree.compact(COMPACT_PARTIAL_MAX_NODES));
            let pause = PARTIAL_EMIT_INTERVAL.max(started.elapsed() * PREVIEW_COST_SHARE);
            self.next_preview = Some(Instant::now() + pause);
        }
    }
}

fn expand_tilde(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw == "~"
        && let Some(h) = dirs::home_dir()
    {
        return h;
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(h) = dirs::home_dir()
    {
        return h.join(rest);
    }
    path.to_path_buf()
}

pub fn scan_disk(
    root_path: &Path,
    options: &ScanOptions,
    progress: Arc<ScanProgress>,
) -> anyhow::Result<DiskTree> {
    scan(root_path, options, progress, false, |_| {})
}

pub fn scan_disk_streaming<F>(
    root_path: &Path,
    options: &ScanOptions,
    progress: Arc<ScanProgress>,
    on_partial: F,
) -> anyhow::Result<DiskTree>
where
    F: Fn(DiskTree) + Send + Sync,
{
    scan(root_path, options, progress, true, on_partial)
}

fn scan<F>(
    root_path: &Path,
    options: &ScanOptions,
    progress: Arc<ScanProgress>,
    previews: bool,
    on_partial: F,
) -> anyhow::Result<DiskTree>
where
    F: Fn(DiskTree) + Send + Sync,
{
    let expanded = expand_tilde(root_path);
    let canonical = fs::canonicalize(&expanded).unwrap_or(expanded);
    let root_meta = fs::symlink_metadata(&canonical)?;
    let root_str = canonical.to_string_lossy().into_owned();

    let boundary = Boundary {
        #[cfg(unix)]
        device: Some(root_meta.dev()),
        #[cfg(not(unix))]
        device: None,
        skip_aliases: !canonical.starts_with(DATA_VOLUME),
    };

    let seen_inodes: Mutex<HashSet<(u64, u64)>> = Mutex::new(HashSet::new());

    let read_dir = fs::read_dir(&canonical)?;

    let mut top_subdirs: Vec<(PathBuf, String, i64)> = Vec::new();
    let mut top_children: Vec<DirEntryNode> = Vec::new();

    for item in read_dir {
        if progress.cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entry) = item else {
            progress.note_unreadable(&canonical);
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !options.include_hidden && name.starts_with('.') {
            continue;
        }
        if options.exclude_names.iter().any(|ex| ex == &name) {
            continue;
        }
        let child_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&child_path) else {
            progress.note_unreadable(&child_path);
            continue;
        };
        let mtime = meta_mtime(&meta);
        let ft = meta.file_type();
        if ft.is_symlink() {
            top_children.push(DirEntryNode {
                name,
                kind: NodeKind::Link,
                logical_size: meta.len(),
                allocated_size: 0,
                file_count: 1,
                mtime,
                identity: FileIdentity::observe(&meta),
                children: Vec::new(),
            });
        } else if ft.is_dir() {
            if is_skipped_mount_or_cloud(&child_path, &meta, boundary, options) {
                top_children.push(DirEntryNode {
                    name,
                    kind: NodeKind::Mount,
                    logical_size: 0,
                    allocated_size: 0,
                    file_count: 0,
                    mtime,
                    identity: FileIdentity::observe(&meta),
                    children: Vec::new(),
                });
            } else {
                top_children.push(DirEntryNode {
                    name: name.clone(),
                    kind: NodeKind::Dir,
                    logical_size: 0,
                    allocated_size: 0,
                    file_count: 0,
                    mtime,
                    identity: FileIdentity::observe(&meta),
                    children: Vec::new(),
                });
                top_subdirs.push((child_path, name, mtime));
            }
        } else if ft.is_file() {
            let logical = meta.len();
            let allocated = measure_allocated(&meta, &seen_inodes);
            progress.files.fetch_add(1, Ordering::Relaxed);
            progress.bytes.fetch_add(allocated, Ordering::Relaxed);
            top_children.push(DirEntryNode {
                name,
                kind: NodeKind::File,
                logical_size: logical,
                allocated_size: allocated,
                file_count: 1,
                mtime,
                identity: FileIdentity::observe(&meta),
                children: Vec::new(),
            });
        }
    }

    let mut tree = DiskTree::new(&root_str);
    let root_id = tree.root;
    tree.get_mut(root_id).mtime = meta_mtime(&root_meta);
    let top_ids = top_children
        .into_iter()
        .map(|child| {
            let name = child.name.clone();
            (name, insert_into_tree(&mut tree, root_id, child))
        })
        .collect();
    let live = Mutex::new(LiveStreamState {
        tree,
        top_ids,
        next_preview: previews.then(Instant::now),
    });

    if options.max_depth > 0 && !top_subdirs.is_empty() {
        top_subdirs
            .into_par_iter()
            .for_each(|(top_path, top_name, _mtime)| {
                if progress.cancel.load(Ordering::Relaxed) {
                    return;
                }
                progress.dirs.fetch_add(1, Ordering::Relaxed);
                *progress.current_path.write() = top_path.to_string_lossy().into_owned();

                let Ok(rd) = fs::read_dir(&top_path) else {
                    progress.note_unreadable(&top_path);
                    return;
                };

                let mut d2_subdirs: Vec<_> = Vec::new();
                let mut d2_direct: Vec<DirEntryNode> = Vec::new();

                for item in rd {
                    if progress.cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(entry) = item else {
                        progress.note_unreadable(&top_path);
                        continue;
                    };
                    let cname = entry.file_name().to_string_lossy().into_owned();
                    if !options.include_hidden && cname.starts_with('.') {
                        continue;
                    }
                    if options.exclude_names.iter().any(|ex| ex == &cname) {
                        continue;
                    }
                    let cpath = entry.path();
                    let Ok(meta) = fs::symlink_metadata(&cpath) else {
                        progress.note_unreadable(&cpath);
                        continue;
                    };
                    let cmtime = meta_mtime(&meta);
                    let ft = meta.file_type();
                    if ft.is_symlink() {
                        d2_direct.push(DirEntryNode {
                            name: cname,
                            kind: NodeKind::Link,
                            logical_size: meta.len(),
                            allocated_size: 0,
                            file_count: 1,
                            mtime: cmtime,
                            identity: FileIdentity::observe(&meta),
                            children: Vec::new(),
                        });
                    } else if ft.is_dir() {
                        if is_skipped_mount_or_cloud(&cpath, &meta, boundary, options) {
                            d2_direct.push(DirEntryNode {
                                name: cname,
                                kind: NodeKind::Mount,
                                logical_size: 0,
                                allocated_size: 0,
                                file_count: 0,
                                mtime: cmtime,
                                identity: FileIdentity::observe(&meta),
                                children: Vec::new(),
                            });
                        } else if options.max_depth > 1 {
                            d2_subdirs.push((cpath, cname, cmtime, FileIdentity::observe(&meta)));
                        } else {
                            d2_direct.push(DirEntryNode {
                                name: cname,
                                kind: NodeKind::Dir,
                                logical_size: 0,
                                allocated_size: 0,
                                file_count: 0,
                                mtime: cmtime,
                                identity: FileIdentity::observe(&meta),
                                children: Vec::new(),
                            });
                        }
                    } else if ft.is_file() {
                        let logical = meta.len();
                        let allocated = measure_allocated(&meta, &seen_inodes);
                        progress.files.fetch_add(1, Ordering::Relaxed);
                        progress.bytes.fetch_add(allocated, Ordering::Relaxed);
                        d2_direct.push(DirEntryNode {
                            name: cname,
                            kind: NodeKind::File,
                            logical_size: logical,
                            allocated_size: allocated,
                            file_count: 1,
                            mtime: cmtime,
                            identity: FileIdentity::observe(&meta),
                            children: Vec::new(),
                        });
                    }
                }

                if !d2_direct.is_empty() {
                    let mut guard = live.lock();
                    guard.add(&top_name, d2_direct);
                    guard.maybe_emit(&on_partial);
                }

                d2_subdirs
                    .into_par_iter()
                    .for_each(|(d2_path, d2_name, d2_mtime, identity)| {
                        if let Some(mut child) =
                            walk_dir(&d2_path, 2, options, boundary, &seen_inodes, &progress)
                        {
                            child.name = d2_name;
                            child.identity = identity;
                            child.mtime = d2_mtime;
                            let mut guard = live.lock();
                            guard.add(&top_name, vec![child]);
                            guard.maybe_emit(&on_partial);
                        }
                    });
            });
    }

    let mut tree = live.into_inner().tree;
    tree.finalize_sizes();
    tree.nodes.shrink_to_fit();
    Ok(tree)
}

fn insert_into_tree(tree: &mut DiskTree, parent: NodeId, node: DirEntryNode) -> NodeId {
    let id = tree.add_child(
        parent,
        node.name,
        node.kind,
        heft_core::tree::EntryStats {
            logical_size: node.logical_size,
            allocated_size: node.allocated_size,
            file_count: node.file_count,
            mtime: node.mtime,
        },
    );
    tree.get_mut(id).identity = node.identity;
    for child in node.children {
        insert_into_tree(tree, id, child);
    }
    id
}

pub(crate) fn file_time(time: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    let seconds = match time.ok()?.duration_since(UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_secs()).ok()?,
        Err(before) => {
            let duration = before.duration();
            -i64::try_from(duration.as_secs()).ok()? - i64::from(duration.subsec_nanos() != 0)
        }
    };
    (!matches!(seconds, -1 | 0)).then_some(seconds)
}

pub fn meta_mtime(meta: &fs::Metadata) -> i64 {
    file_time(meta.modified()).unwrap_or_default()
}

#[cfg(target_os = "macos")]
fn is_macos_cloud_sync_root(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.ends_with("/Library/CloudStorage") || s.ends_with("/Library/Mobile Documents")
}

#[cfg(target_os = "macos")]
fn is_macos_cloud_placeholder(meta: &fs::Metadata) -> bool {
    use std::os::darwin::fs::MetadataExt as DarwinMeta;
    meta.st_flags() & MACOS_SF_DATALESS_FLAG != 0
}

fn is_skipped_mount_or_cloud(
    path: &Path,
    meta: &fs::Metadata,
    boundary: Boundary,
    options: &ScanOptions,
) -> bool {
    #[cfg(unix)]
    if options.same_filesystem
        && let Some(device) = boundary.device
        && meta.dev() != device
    {
        return true;
    }
    if boundary.skip_aliases && FIRMLINK_ALIASES.contains(path) {
        return true;
    }
    #[cfg(target_os = "macos")]
    if options.skip_cloud_storage && is_macos_cloud_sync_root(path) {
        return true;
    }
    let _ = (path, meta, boundary, options);
    false
}

fn walk_dir(
    path: &Path,
    depth: usize,
    options: &ScanOptions,
    boundary: Boundary,
    seen_inodes: &Mutex<HashSet<(u64, u64)>>,
    progress: &Arc<ScanProgress>,
) -> Option<DirEntryNode> {
    if progress.cancel.load(Ordering::Relaxed) {
        return None;
    }

    progress.dirs.fetch_add(1, Ordering::Relaxed);
    if depth <= 3 {
        *progress.current_path.write() = path.to_string_lossy().into_owned();
    }

    let read_dir = match fs::read_dir(path) {
        Ok(rd) => rd,
        Err(_) => {
            progress.note_unreadable(path);
            return None;
        }
    };

    let mut subdirs: Vec<_> = Vec::new();
    let mut files: Vec<DirEntryNode> = Vec::new();

    for item in read_dir {
        if progress.cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entry) = item else {
            progress.note_unreadable(path);
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !options.include_hidden && name.starts_with('.') {
            continue;
        }
        if options.exclude_names.iter().any(|ex| ex == &name) {
            continue;
        }
        let child_path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&child_path) else {
            progress.note_unreadable(&child_path);
            continue;
        };

        let mtime = meta_mtime(&meta);
        let ft = meta.file_type();
        if ft.is_symlink() {
            files.push(DirEntryNode {
                name,
                kind: NodeKind::Link,
                logical_size: meta.len(),
                allocated_size: 0,
                file_count: 1,
                mtime,
                identity: FileIdentity::observe(&meta),
                children: Vec::new(),
            });
            continue;
        }

        if ft.is_dir() {
            if is_skipped_mount_or_cloud(&child_path, &meta, boundary, options) {
                files.push(DirEntryNode {
                    name,
                    kind: NodeKind::Mount,
                    logical_size: 0,
                    allocated_size: 0,
                    file_count: 0,
                    mtime,
                    identity: FileIdentity::observe(&meta),
                    children: Vec::new(),
                });
                continue;
            }
            subdirs.push((child_path, name, mtime, FileIdentity::observe(&meta)));
        } else if ft.is_file() {
            let logical = meta.len();
            let allocated = measure_allocated(&meta, seen_inodes);
            progress.files.fetch_add(1, Ordering::Relaxed);
            progress.bytes.fetch_add(allocated, Ordering::Relaxed);

            files.push(DirEntryNode {
                name,
                kind: NodeKind::File,
                logical_size: logical,
                allocated_size: allocated,
                file_count: 1,
                mtime,
                identity: FileIdentity::observe(&meta),
                children: Vec::new(),
            });
        }
    }

    let sub_nodes: Vec<DirEntryNode> = if depth < options.max_depth && !subdirs.is_empty() {
        subdirs
            .into_par_iter()
            .filter_map(|(sub_path, name, mtime, identity)| {
                let mut child = walk_dir(
                    &sub_path,
                    depth + 1,
                    options,
                    boundary,
                    seen_inodes,
                    progress,
                )?;
                child.name = name;
                child.identity = identity;
                child.mtime = mtime;
                Some(child)
            })
            .collect()
    } else {
        Vec::new()
    };

    files.extend(sub_nodes);

    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());

    Some(DirEntryNode {
        name,
        kind: NodeKind::Dir,
        logical_size: 0,
        allocated_size: 0,
        file_count: 0,
        mtime: 0,
        identity: None,
        children: files,
    })
}

#[cfg(unix)]
fn measure_allocated(meta: &fs::Metadata, seen_inodes: &Mutex<HashSet<(u64, u64)>>) -> u64 {
    #[cfg(target_os = "macos")]
    if is_macos_cloud_placeholder(meta) {
        return 0;
    }

    if meta.nlink() > 1 {
        let key = (meta.dev(), meta.ino());
        let mut guard = seen_inodes.lock();
        if !guard.insert(key) {
            return 0;
        }
    }

    allocated_bytes(meta)
}

#[cfg(unix)]
pub fn allocated_bytes(meta: &fs::Metadata) -> u64 {
    meta.blocks().saturating_mul(UNIX_BLOCK_SIZE_BYTES)
}

#[cfg(not(unix))]
pub fn allocated_bytes(meta: &fs::Metadata) -> u64 {
    meta.len()
}

#[cfg(not(unix))]
fn measure_allocated(meta: &fs::Metadata, _seen_inodes: &Mutex<HashSet<(u64, u64)>>) -> u64 {
    allocated_bytes(meta)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn unreadable_examples_keep_a_bounded_sample() {
        let progress = ScanProgress::default();
        for i in 0..15 {
            progress.note_unreadable(Path::new(&format!("/fixture/{i}")));
        }
        assert_eq!(progress.unreadable.load(Ordering::Relaxed), 15);
        assert_eq!(progress.unreadable_examples.lock().len(), 8);
    }

    #[cfg(unix)]
    #[test]
    fn allocation_fixture_measures_links_and_sparse_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source");
        let hard = dir.path().join("hard");
        let hole = dir.path().join("hole");
        fs::write(&path, vec![42; 65536]).unwrap();
        fs::hard_link(&path, &hard).unwrap();
        fs::File::create(&hole).unwrap().set_len(2097152).unwrap();
        let seen = Mutex::default();
        let blocks = |p: &Path| measure_allocated(&fs::metadata(p).unwrap(), &seen);
        let source = fs::metadata(&path).unwrap();
        assert_eq!(blocks(&path), source.blocks() * 512);
        assert_eq!(blocks(&hard), 0);
        assert!(blocks(&hole) < fs::metadata(&hole).unwrap().len());
        #[cfg(target_os = "macos")]
        {
            let clone = dir.path().join("clone");
            assert!(
                std::process::Command::new("/bin/cp")
                    .arg("-c")
                    .arg(&path)
                    .arg(&clone)
                    .status()
                    .unwrap()
                    .success()
            );
            let meta = fs::metadata(&clone).unwrap();
            assert_ne!(source.ino(), meta.ino());
            assert_eq!(blocks(&clone), meta.blocks() * 512);
            assert!(meta.blocks() > 0);
        }
    }

    #[test]
    fn test_scan_disk_and_hardlinks() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("sub");
        fs::create_dir_all(&sub).unwrap();
        let f1 = sub.join("a.bin");
        {
            let mut file = fs::File::create(&f1).unwrap();
            file.write_all(&vec![42u8; 16 * 1024]).unwrap();
        }
        let f2 = sub.join("a_hardlink.bin");
        fs::hard_link(&f1, &f2).unwrap();

        let progress = Arc::new(ScanProgress::default());
        let tree = scan_disk(dir.path(), &ScanOptions::default(), progress).unwrap();
        assert_eq!(tree.total_files(), 2);
        assert!(tree.total_bytes() >= 16 * 1024);
        assert!(tree.total_bytes() < 32 * 1024 + 8192);
    }

    #[test]
    fn data_volume_copies_of_firmlinked_folders_are_aliases() {
        let aliases = firmlink_aliases("/Users\tUsers\n/usr/local\tusr/local\n\nmalformed\n");
        assert_eq!(aliases.len(), 2);
        assert!(aliases.contains(Path::new("/System/Volumes/Data/Users")));
        assert!(aliases.contains(Path::new("/System/Volumes/Data/usr/local")));
        assert!(!aliases.contains(Path::new("/Users")));
        #[cfg(target_os = "macos")]
        assert!(FIRMLINK_ALIASES.contains(Path::new("/System/Volumes/Data/Users")));
    }

    #[test]
    fn test_expand_tilde_and_streaming() {
        let expanded = expand_tilde(Path::new("~"));
        assert!(expanded.is_absolute());

        let dir = tempfile::tempdir().unwrap();
        for i in 0..4 {
            let sub = dir.path().join(format!("d{i}"));
            fs::create_dir_all(&sub).unwrap();
            fs::write(sub.join("f.bin"), vec![1u8; 4096]).unwrap();
        }
        let seen = AtomicUsize::new(0);
        let tree = scan_disk_streaming(
            dir.path(),
            &ScanOptions::default(),
            Arc::new(ScanProgress::default()),
            |_partial| {
                seen.fetch_add(1, Ordering::Relaxed);
            },
        )
        .unwrap();
        assert_eq!(tree.total_files(), 4);
        assert!(seen.load(Ordering::Relaxed) > 0);
        let quiet = scan_disk(
            dir.path(),
            &ScanOptions::default(),
            Arc::new(ScanProgress::default()),
        )
        .unwrap();
        assert_eq!(tree.total_bytes(), quiet.total_bytes());
        let names = |tree: &DiskTree| -> Vec<String> {
            let folders = tree.children(tree.root);
            folders.iter().map(|&id| tree.full_path(id)).collect()
        };
        assert_eq!(names(&tree), names(&quiet));
    }
}

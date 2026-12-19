use heft_core::tree::{DiskTree, FileIdentity, NodeKind};
use parking_lot::{Mutex, RwLock};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

#[derive(Debug, Clone)]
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
    pub cancel: AtomicBool,
    pub current_path: RwLock<String>,
}

impl Default for ScanProgress {
    fn default() -> Self {
        Self {
            files: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            dirs: AtomicU64::new(0),
            unreadable: AtomicU64::new(0),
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
    top_children: Vec<DirEntryNode>,
    top_index: HashMap<String, usize>,
    last_emit: Instant,
}

const PARTIAL_EMIT_INTERVAL: Duration = Duration::from_millis(150);
const COMPACT_PARTIAL_MAX_NODES: usize = 20_000;
const UNIX_BLOCK_SIZE_BYTES: u64 = 512;
#[cfg(target_os = "macos")]
const MACOS_SF_DATALESS_FLAG: u32 = 0x4000_0000;

impl LiveStreamState {
    fn maybe_emit<F: Fn(DiskTree)>(&mut self, root_str: &str, on_partial: &F) {
        if self.last_emit.elapsed() >= PARTIAL_EMIT_INTERVAL {
            self.last_emit = Instant::now();
            let tree = build_tree_from_entries(root_str, &self.top_children)
                .compact(COMPACT_PARTIAL_MAX_NODES);
            on_partial(tree);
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
    scan_disk_streaming(root_path, options, progress, |_| {})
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
    let expanded = expand_tilde(root_path);
    let canonical = fs::canonicalize(&expanded).unwrap_or(expanded);
    let root_meta = fs::symlink_metadata(&canonical)?;
    let root_str = canonical.to_string_lossy().into_owned();

    #[cfg(unix)]
    let root_dev = Some(root_meta.dev());
    #[cfg(not(unix))]
    let root_dev: Option<u64> = None;

    let seen_inodes: Mutex<HashSet<(u64, u64)>> = Mutex::new(HashSet::new());

    let read_dir = fs::read_dir(&canonical)?;

    let mut top_subdirs: Vec<(PathBuf, String, i64)> = Vec::new();
    let mut top_children: Vec<DirEntryNode> = Vec::new();
    let mut top_index: HashMap<String, usize> = HashMap::new();

    for item in read_dir {
        if progress.cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entry) = item else {
            progress.unreadable.fetch_add(1, Ordering::Relaxed);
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
            progress.unreadable.fetch_add(1, Ordering::Relaxed);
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
            if is_skipped_mount_or_cloud(&child_path, &meta, root_dev, options) {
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
                let slot = top_children.len();
                top_index.insert(name.clone(), slot);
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

    let live = Mutex::new(LiveStreamState {
        top_children,
        top_index,
        last_emit: Instant::now() - Duration::from_millis(120),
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
                    progress.unreadable.fetch_add(1, Ordering::Relaxed);
                    return;
                };

                let mut d2_subdirs: Vec<_> = Vec::new();
                let mut d2_direct: Vec<DirEntryNode> = Vec::new();

                for item in rd {
                    if progress.cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(entry) = item else {
                        progress.unreadable.fetch_add(1, Ordering::Relaxed);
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
                        progress.unreadable.fetch_add(1, Ordering::Relaxed);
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
                        if is_skipped_mount_or_cloud(&cpath, &meta, root_dev, options) {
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
                    if let Some(&slot) = guard.top_index.get(&top_name) {
                        guard.top_children[slot].children.extend(d2_direct);
                    }
                    guard.maybe_emit(&root_str, &on_partial);
                }

                d2_subdirs
                    .into_par_iter()
                    .for_each(|(d2_path, d2_name, d2_mtime, identity)| {
                        if let Some(mut child) =
                            walk_dir(&d2_path, 2, options, root_dev, &seen_inodes, &progress)
                        {
                            child.name = d2_name;
                            child.identity = identity;
                            child.mtime = d2_mtime;
                            let mut guard = live.lock();
                            if let Some(&slot) = guard.top_index.get(&top_name) {
                                guard.top_children[slot].children.push(child);
                            }
                            guard.maybe_emit(&root_str, &on_partial);
                        }
                    });
            });
    }

    let final_children = live.into_inner().top_children;
    let tree = build_tree_from_entries(&root_str, &final_children);
    Ok(tree)
}

fn build_tree_from_entries(root_str: &str, children: &[DirEntryNode]) -> DiskTree {
    let mut tree = DiskTree::new(root_str);
    let root_id = tree.root;
    for child in children {
        insert_into_tree(&mut tree, root_id, child);
    }
    tree.finalize_sizes();
    tree
}

fn insert_into_tree(tree: &mut DiskTree, parent: u32, node: &DirEntryNode) {
    let id = tree.add_child(
        parent,
        node.name.clone(),
        node.kind,
        heft_core::tree::EntryStats {
            logical_size: node.logical_size,
            allocated_size: node.allocated_size,
            file_count: node.file_count,
            mtime: node.mtime,
        },
    );
    tree.get_mut(id).identity = node.identity;
    for child in &node.children {
        insert_into_tree(tree, id, child);
    }
}

fn meta_mtime(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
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
    root_dev: Option<u64>,
    options: &ScanOptions,
) -> bool {
    #[cfg(unix)]
    if options.same_filesystem
        && let Some(rdev) = root_dev
        && meta.dev() != rdev
    {
        return true;
    }
    #[cfg(target_os = "macos")]
    if options.skip_cloud_storage && is_macos_cloud_sync_root(path) {
        return true;
    }
    let _ = (path, meta, root_dev, options);
    false
}

fn walk_dir(
    path: &Path,
    depth: usize,
    options: &ScanOptions,
    root_dev: Option<u64>,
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
            progress.unreadable.fetch_add(1, Ordering::Relaxed);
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
            progress.unreadable.fetch_add(1, Ordering::Relaxed);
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
            progress.unreadable.fetch_add(1, Ordering::Relaxed);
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
            if is_skipped_mount_or_cloud(&child_path, &meta, root_dev, options) {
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
                    root_dev,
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

    let blocks_bytes = meta.blocks().saturating_mul(UNIX_BLOCK_SIZE_BYTES);
    if blocks_bytes == 0 && meta.len() > 0 {
        0
    } else {
        blocks_bytes
    }
}

#[cfg(not(unix))]
fn measure_allocated(meta: &fs::Metadata, _seen_inodes: &Mutex<HashSet<(u64, u64)>>) -> u64 {
    meta.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::AtomicUsize;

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
    }
}

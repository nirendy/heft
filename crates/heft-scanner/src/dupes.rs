use heft_core::dupes::{DuplicateGroup, DuplicateReport};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use xxhash_rust::xxh3::Xxh3;

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

const PARTIAL_CHUNK: usize = 8192;

pub fn find_duplicates(root: &Path, min_size: u64) -> anyhow::Result<DuplicateReport> {
    let mut candidates: Vec<(u64, PathBuf)> = Vec::new();
    let mut seen_inodes: HashSet<(u64, u64)> = HashSet::new();
    let mut files_scanned = 0u64;

    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let ft = meta.file_type();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                files_scanned += 1;
                let size = meta.len();
                if size < min_size {
                    continue;
                }
                #[cfg(unix)]
                if meta.nlink() > 1 && !seen_inodes.insert((meta.dev(), meta.ino())) {
                    continue;
                }
                candidates.push((size, path));
            }
        }
    }

    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    for (size, path) in candidates {
        by_size.entry(size).or_default().push(path);
    }

    let size_groups: Vec<(u64, Vec<PathBuf>)> = by_size
        .into_iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .collect();

    let partial_pairs: Vec<(u64, PathBuf)> = size_groups
        .into_iter()
        .flat_map(|(size, paths)| paths.into_iter().map(move |p| (size, p)))
        .collect();

    let partial_results: Vec<Option<((u64, u64), PathBuf)>> = partial_pairs
        .into_par_iter()
        .map(|(size, path)| partial_hash(&path, size).ok().map(|h| ((size, h), path)))
        .collect();

    let mut by_partial: HashMap<(u64, u64), Vec<PathBuf>> = HashMap::new();
    for item in partial_results.into_iter().flatten() {
        by_partial.entry(item.0).or_default().push(item.1);
    }

    let full_candidates: Vec<(u64, PathBuf)> = by_partial
        .into_iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .flat_map(|((size, _), paths)| paths.into_iter().map(move |p| (size, p)))
        .collect();

    let files_hashed = full_candidates.len() as u64;

    let full_results: Vec<Option<((u64, u64), PathBuf)>> = full_candidates
        .into_par_iter()
        .map(|(size, path)| full_hash(&path).ok().map(|h| ((size, h), path)))
        .collect();

    let mut by_full: HashMap<(u64, u64), Vec<PathBuf>> = HashMap::new();
    for item in full_results.into_iter().flatten() {
        by_full.entry(item.0).or_default().push(item.1);
    }

    let mut groups: Vec<DuplicateGroup> = by_full
        .into_iter()
        .filter(|(_, paths)| paths.len() >= 2)
        .map(|((size, hash), mut paths)| {
            paths.sort();
            let wasted = size.saturating_mul((paths.len() - 1) as u64);
            DuplicateGroup {
                hash: format!("{hash:016x}"),
                file_size: size,
                wasted_bytes: wasted,
                paths: paths
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
            }
        })
        .collect();

    groups.sort_by_key(|b| std::cmp::Reverse(b.wasted_bytes));
    let total_wasted_bytes = groups.iter().map(|g| g.wasted_bytes).sum();

    Ok(DuplicateReport {
        root_path: root.to_string_lossy().into_owned(),
        min_size,
        files_scanned,
        files_hashed,
        total_wasted_bytes,
        groups,
    })
}

fn partial_hash(path: &Path, size: u64) -> std::io::Result<u64> {
    let mut f = File::open(path)?;
    let mut hasher = Xxh3::new();
    let mut buf = [0u8; PARTIAL_CHUNK];
    let n = f.read(&mut buf)?;
    hasher.update(&buf[..n]);
    if size > PARTIAL_CHUNK as u64 {
        let seek_pos = size.saturating_sub(PARTIAL_CHUNK as u64);
        f.seek(SeekFrom::Start(seek_pos))?;
        let n2 = f.read(&mut buf)?;
        hasher.update(&buf[..n2]);
    }
    Ok(hasher.digest())
}

fn full_hash(path: &Path) -> std::io::Result<u64> {
    let mut f = File::open(path)?;
    let mut hasher = Xxh3::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.digest())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn test_find_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let data = vec![7u8; 4096];
        for name in ["one.bin", "two.bin"] {
            let mut f = File::create(dir.path().join(name)).unwrap();
            f.write_all(&data).unwrap();
        }
        let mut unique = File::create(dir.path().join("unique.bin")).unwrap();
        unique.write_all(&vec![9u8; 4096]).unwrap();

        let report = find_duplicates(dir.path(), 1024).unwrap();
        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.groups[0].paths.len(), 2);
        assert_eq!(report.total_wasted_bytes, 4096);
    }
}

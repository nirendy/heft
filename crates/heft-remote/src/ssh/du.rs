use super::{SshEndpoint, session};
use anyhow::{Result, ensure};
use heft_core::scan_preview::ScanPreview;
use heft_core::tree::{DiskTree, EntryStats, NONE, NodeId, NodeKind};
use heft_scanner::{ScanOptions, ScanProgress};
use std::collections::HashMap;
use std::io::{Error, ErrorKind};
use std::time::{Duration, Instant};

pub(super) fn scan(
    endpoint: &SshEndpoint,
    path: &str,
    options: &ScanOptions,
    progress: &ScanProgress,
    on_progress: &mut dyn FnMut(u64, u64, &str),
    on_partial: &dyn Fn(DiskTree),
) -> Result<DiskTree> {
    ensure!(
        !path.is_empty() && !path.contains(['\n', '\r', '\0']),
        Error::from(ErrorKind::InvalidInput)
    );
    ensure!(options.include_hidden, Error::from(ErrorKind::Unsupported));
    let mut command = endpoint.base_ssh_command();
    let depth = options.max_depth.min(8);
    let filesystem = if options.same_filesystem { "-x" } else { "" };
    command.arg(format!(
        r#"IFS= read -r target || exit 2
case "$target" in
  '~') target="$HOME" ;;
  '~/'*) target="$HOME/${{target#??}}" ;;
  /*) ;;
  *) target="$PWD/$target" ;;
esac
[ -d "$target" ] || exit 2
printf 'ROOT:%s\n' "$target"
exec du -k {filesystem} -d {depth} "$target""#
    ));
    let mut output = DirectoryTotals::default();
    let mut last = None;
    let status = session::run(
        command,
        path.as_bytes(),
        &progress.cancel,
        64 * 1024,
        |line| {
            let line = std::str::from_utf8(line)?;
            if let Some((tree, current)) = output.record(line)?
                && last.is_none_or(|time: Instant| time.elapsed() >= Duration::from_millis(500))
            {
                last = Some(Instant::now());
                on_progress(0, tree.total_bytes(), current);
                on_partial(ScanPreview::from_tree(tree).into_tree());
            }
            Ok(())
        },
    )?;
    ensure!(
        matches!(status, session::Exit::Success),
        Error::from(ErrorKind::NotFound)
    );
    output.finish()
}

const MAX_NODES: usize = 80_000;

#[derive(Default)]
struct DirectoryTotals {
    tree: Option<DiskTree>,
    directories: HashMap<(NodeId, String), NodeId>,
    complete: bool,
}

impl DirectoryTotals {
    fn record<'a>(&mut self, line: &'a str) -> Result<Option<(&DiskTree, &'a str)>> {
        ensure!(!self.complete, Error::from(ErrorKind::InvalidData));
        if self.tree.is_none() {
            let root = line
                .strip_prefix("ROOT:")
                .filter(|s| s.starts_with('/'))
                .ok_or_else(|| Error::from(ErrorKind::InvalidData))?;
            self.tree = Some(DiskTree::new(root));
            return Ok(None);
        }
        let tree = self
            .tree
            .as_mut()
            .ok_or_else(|| Error::from(ErrorKind::InvalidData))?;
        let (blocks, path) = line
            .split_once('\t')
            .ok_or_else(|| Error::from(ErrorKind::InvalidData))?;
        let bytes = blocks.trim().parse::<u64>()?.saturating_mul(1024);
        let normalized = heft_core::format::normalize_path(path);
        let relative = std::path::Path::new(&normalized).strip_prefix(&tree.root_path)?;
        let mut id = tree.root;
        for component in relative.components() {
            let std::path::Component::Normal(name) = component else {
                return Err(Error::from(ErrorKind::InvalidData).into());
            };
            let name = name.to_string_lossy().into_owned();
            id = match self.directories.entry((id, name)) {
                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    ensure!(
                        tree.nodes.len() < MAX_NODES,
                        Error::from(ErrorKind::FileTooLarge)
                    );
                    let child = tree.add_child(id, entry.key().1.clone(), NodeKind::Dir, stats(0));
                    *entry.insert(child)
                }
            };
        }
        self.complete = id == tree.root;
        let own = bytes
            .checked_sub(tree.get(id).allocated_size)
            .ok_or_else(|| Error::from(ErrorKind::InvalidData))?;
        if own > 0 && tree.get(id).first_child != NONE {
            ensure!(
                tree.nodes.len() < MAX_NODES,
                Error::from(ErrorKind::FileTooLarge)
            );
            tree.add_child(id, String::new(), NodeKind::SmallFiles, stats(own));
        }
        while id != NONE {
            let node = tree.get_mut(id);
            node.allocated_size = node.allocated_size.saturating_add(own);
            node.logical_size = node.allocated_size;
            id = node.parent;
        }
        Ok(Some((tree, path)))
    }

    fn finish(self) -> Result<DiskTree> {
        ensure!(self.complete, Error::from(ErrorKind::UnexpectedEof));
        let mut tree = self
            .tree
            .ok_or_else(|| Error::from(ErrorKind::UnexpectedEof))?;
        tree.finalize_sizes();
        Ok(tree)
    }
}

fn stats(bytes: u64) -> EntryStats {
    EntryStats {
        logical_size: bytes,
        allocated_size: bytes,
        file_count: 0,
        mtime: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_du_output_avoids_double_counting() -> Result<()> {
        let mut output = DirectoryTotals::default();
        output.record("ROOT:/demo")?;
        let (partial, _) = output.record("100\t/demo/sub")?.unwrap();
        assert_eq!(partial.total_bytes(), 100 * 1024);
        output.record("150\t/demo")?;
        assert_eq!(output.finish()?.total_bytes(), 150 * 1024);

        let mut root_only = DirectoryTotals::default();
        root_only.record("ROOT:/demo")?;
        root_only.record("42\t/demo")?;
        assert_eq!(root_only.finish()?.total_bytes(), 42 * 1024);
        Ok(())
    }
}

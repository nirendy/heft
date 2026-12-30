use crate::browse::{BrowseReply, BrowseRow};
use heft_core::listing::EntryKind;
use heft_core::tree::{VirtualNodeKind, VirtualTree};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    By(i64),
    OnlyBefore(u64),
    OnlyAfter(u64),
    TooSmallToTell,
}

impl Change {
    pub fn magnitude(self) -> u64 {
        match self {
            Self::By(bytes) => bytes.unsigned_abs(),
            Self::OnlyBefore(bytes) | Self::OnlyAfter(bytes) => bytes,
            Self::TooSmallToTell => 0,
        }
    }

    pub fn share_of(self, size_after: u64) -> f32 {
        const UNSURE: f32 = 0.5;
        match self {
            Self::By(bytes) => {
                let before = size_after.saturating_add_signed(-bytes);
                bytes as f32 / size_after.max(before).max(1) as f32
            }
            Self::OnlyBefore(_) => -UNSURE,
            Self::OnlyAfter(_) => UNSURE,
            Self::TooSmallToTell => 0.0,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Comparison {
    pub changes: HashMap<String, Change>,
    pub in_chart: Vec<Change>,
    pub grew: u64,
    pub shrank: u64,
    pub in_one_scan: u64,
}

pub(crate) fn compare(before: BrowseReply, after: &mut BrowseReply) -> Comparison {
    let changes = compare_rows(before.rows, &mut after.rows);
    let mut comparison = Comparison {
        in_chart: compare_charts(&before.chart, &after.chart, &changes),
        changes,
        ..Default::default()
    };
    for change in comparison.changes.values() {
        match change {
            Change::By(bytes) if *bytes > 0 => comparison.grew += bytes.unsigned_abs(),
            Change::By(bytes) => comparison.shrank += bytes.unsigned_abs(),
            Change::OnlyBefore(bytes) | Change::OnlyAfter(bytes) => {
                comparison.in_one_scan += bytes;
            }
            Change::TooSmallToTell => {}
        }
    }
    comparison
}

fn compare_rows(before: Vec<BrowseRow>, after: &mut Vec<BrowseRow>) -> HashMap<String, Change> {
    let folded_before = Folded::among(&before);
    let folded_after = Folded::among(after);
    let mut folded_change = signed(folded_after.bytes) - signed(folded_before.bytes);
    let mut earlier: HashMap<String, BrowseRow> = before
        .into_iter()
        .map(|row| (row.key().to_owned(), row))
        .collect();
    let mut changes = HashMap::new();

    for row in after.iter().filter(|row| !is_folded(row)) {
        let old = earlier.remove(row.key());
        let Some(size) = row.bytes() else {
            continue;
        };
        let change = match old.as_ref().and_then(BrowseRow::bytes) {
            Some(old) if old == 0 && size > 0 && is_folder(row) => Change::OnlyAfter(size),
            Some(old) if old > 0 && size == 0 && is_folder(row) => Change::OnlyBefore(old),
            Some(old) => Change::By(signed(size) - signed(old)),
            None => {
                let hidden = folded_before.could_hide(size);
                if size == 0 {
                    Change::By(0)
                } else if hidden == size {
                    folded_change += signed(size);
                    Change::TooSmallToTell
                } else if hidden == 0 && is_folder(row) {
                    Change::OnlyAfter(size)
                } else {
                    folded_change += signed(hidden);
                    Change::By(signed(size - hidden))
                }
            }
        };
        changes.insert(row.key().to_owned(), change);
    }

    let mut folded_row = after.iter().find(|row| is_folded(row)).cloned();
    for (key, row) in earlier {
        if is_folded(&row) {
            if folded_row.is_none() {
                folded_row = Some(row.clone());
                after.push(row);
            }
            continue;
        }
        let size = row.bytes().unwrap_or(0);
        let hidden = folded_after.could_hide(size);
        if hidden == size {
            folded_change -= signed(size);
            continue;
        }
        let change = if hidden == 0 && is_folder(&row) {
            Change::OnlyBefore(size)
        } else {
            folded_change -= signed(hidden);
            Change::By(signed(hidden) - signed(size))
        };
        changes.insert(key, change);
        after.push(without_size(row));
    }
    if let Some(row) = folded_row {
        changes.insert(row.key().to_owned(), Change::By(folded_change));
    }
    changes
}

#[derive(Default)]
struct Folded {
    bytes: u64,
    largest_possible: u64,
}

impl Folded {
    fn among(rows: &[BrowseRow]) -> Self {
        let folded = rows.iter().filter(|row| is_folded(row));
        let bytes = folded.filter_map(BrowseRow::bytes).sum();
        let listed = rows.iter().filter(|row| !is_folded(row));
        let smallest_listed = listed.filter_map(BrowseRow::bytes).min();
        Self {
            bytes,
            largest_possible: smallest_listed.unwrap_or(bytes).min(bytes),
        }
    }

    fn could_hide(&self, size: u64) -> u64 {
        size.min(self.largest_possible)
    }
}

fn compare_charts(
    before: &VirtualTree,
    after: &VirtualTree,
    rows: &HashMap<String, Change>,
) -> Vec<Change> {
    let groups = groups_in(before);
    let sizes: HashMap<_, u64> = before
        .nodes
        .iter()
        .map(|node| ((groups[node.id], node.address.as_str()), node.size))
        .collect();
    let groups = groups_in(after);
    let mut changes: Vec<Change> = Vec::with_capacity(after.nodes.len());
    for node in &after.nodes {
        let known = sizes.get(&(groups[node.id], node.address.as_str()));
        let by = known.map(|&size| Change::By(signed(node.size) - signed(size)));
        let around = node.parent.and_then(|id| changes.get(id)).copied();
        let is_row = node.parent == Some(after.root);
        changes.push(match (by, around) {
            _ if is_row => rows
                .get(&node.address)
                .copied()
                .unwrap_or(Change::TooSmallToTell),
            _ if node.kind == VirtualNodeKind::OtherFiles => Change::TooSmallToTell,
            (Some(by), _) => by,
            (None, Some(Change::OnlyAfter(_))) => Change::OnlyAfter(node.size),
            (None, Some(Change::By(grew))) if grew > 0 => Change::By(signed(node.size).min(grew)),
            (None, _) => Change::TooSmallToTell,
        });
    }
    changes
}

fn groups_in(chart: &VirtualTree) -> Vec<&str> {
    let mut groups: Vec<&str> = Vec::with_capacity(chart.nodes.len());
    for node in &chart.nodes {
        let around = node.parent.and_then(|id| groups.get(id)).copied();
        groups.push(match &node.kind {
            VirtualNodeKind::DimensionBucket { .. } => &node.address,
            _ => around.unwrap_or_default(),
        });
    }
    groups
}

fn signed(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

fn is_folded(row: &BrowseRow) -> bool {
    row.item()
        .is_some_and(|item| item.entry.kind == EntryKind::Other)
}

fn is_folder(row: &BrowseRow) -> bool {
    row.item()
        .is_some_and(|item| item.entry.kind == EntryKind::Folder)
}

fn without_size(row: BrowseRow) -> BrowseRow {
    match row {
        BrowseRow::Group(group) => BrowseRow::Group(crate::MarkGroup {
            bytes: 0,
            files: 0,
            ..group
        }),
        BrowseRow::Item(item) => BrowseRow::Item(crate::BrowseItem {
            bytes: Some(0),
            ..item
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::{BrowseCache, BrowseRequest, Place};
    use heft_core::HostId;
    use heft_core::tree::{DiskTree, EntryStats, NodeKind};
    use heft_lenses::{LensEngine, LensRoute, starter_config};
    use heft_remote::{HostProfile, Machines, build_transport};
    use std::sync::Arc;

    fn scanned(files: impl IntoIterator<Item = (String, u64)>) -> DiskTree {
        let mut tree = DiskTree::new("/data");
        for (path, bytes) in files {
            let stats = |allocated_size| EntryStats {
                logical_size: allocated_size,
                allocated_size,
                file_count: 1,
                mtime: 0,
            };
            let folders = path.split('/').map(str::to_owned);
            let folder = folders.fold(0, |parent, name| {
                tree.add_child(parent, name, NodeKind::Dir, stats(0))
            });
            tree.add_child(folder, "file".into(), NodeKind::File, stats(bytes));
        }
        tree.finalize_sizes();
        tree
    }

    fn small_folders(from: usize) -> impl Iterator<Item = (String, u64)> {
        (from..from + 200).map(|index| (format!("small-{index}"), 100))
    }

    fn compared(before: DiskTree, after: DiskTree, route: LensRoute) -> Comparison {
        let request = BrowseRequest {
            host_id: HostId::LOCAL,
            ticket: 1,
            place: Place {
                folder: "/data".into(),
                route,
                gather: false,
            },
            sizes: Some(Arc::new(after)),
            before: Some(Arc::new(before)),
            is_saved: true,
            preview: None,
            lenses: Arc::new(LensEngine::new(starter_config("/data")).unwrap()),
            knows_home: true,
        };
        let host = build_transport(&HostProfile::local(), &Machines::default());
        let reply = request.run(host.as_ref(), &BrowseCache::default()).unwrap();
        reply.comparison.unwrap()
    }

    #[test]
    fn items_folded_away_in_a_saved_scan_are_not_reported_as_changes() {
        let large = |bytes| [("large".to_owned(), bytes)];
        let before = large(5_000).into_iter().chain(small_folders(0));
        let grown = [("small-199".to_owned(), 7_100)];
        let after = small_folders(100).filter(|(name, _)| name != "small-199");
        let after = large(9_000).into_iter().chain(after).chain(grown);
        let comparison = compared(
            scanned(before).compact(100),
            scanned(after).compact(100),
            LensRoute::default(),
        );
        assert_eq!(comparison.changes["/data/large"], Change::By(4_000));
        assert_eq!(comparison.changes["/data/small-199"], Change::By(7_000));
        assert_eq!((comparison.grew, comparison.shrank), (11_000, 0));
        assert_eq!(comparison.in_one_scan, 0);
    }

    #[test]
    fn a_lens_shows_no_change_between_a_saved_scan_and_the_same_files_now() {
        let projects =
            || scanned((0..200).map(|i| (format!("repos/app-{i}/node_modules"), 100 + i)));
        let by_tool = LensRoute {
            arrange: vec!["Tool".into()],
            ..Default::default()
        };
        let mut only_node = LensRoute::default();
        only_node.narrow("Tool", Some("Node"));
        for route in [by_tool, only_node] {
            let comparison = compared(projects().compact(100), projects(), route.clone());
            assert!(!comparison.changes.is_empty());
            assert_eq!((comparison.grew, comparison.shrank), (0, 0), "{route:?}");
            assert_eq!(comparison.in_one_scan, 0);
        }
    }
}

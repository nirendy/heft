use heft_core::cleanable::CleanableFinding;
use heft_core::tree::{
    DiskTree, FileIdentity, NodeKind, VirtualNodeId, VirtualNodeKind, VirtualTree,
};
use heft_lenses::CoverageAudit;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

#[derive(Debug, Clone)]
pub struct CleanupTree {
    disk: Weak<DiskTree>,
    audit: Weak<CoverageAudit>,
    pub chart: VirtualTree,
    pub rows: Vec<(VirtualNodeId, usize)>,
    pub candidates: HashMap<VirtualNodeId, usize>,
    pub version: u64,
    pub marked_bytes: u64,
    pub safe_bytes: u64,
    pub safe_count: usize,
}

impl CleanupTree {
    pub fn safe_identity(disk: &DiskTree, finding: &CleanableFinding) -> Option<FileIdentity> {
        let node = disk.get(finding.node_id);
        if finding.safety == heft_core::safety::SafetyVerdict::Safe
            && matches!(node.kind, NodeKind::File | NodeKind::Dir)
        {
            node.identity
        } else {
            None
        }
    }

    pub fn current(&self, disk: &Arc<DiskTree>, audit: Option<&Arc<CoverageAudit>>) -> bool {
        self.disk.ptr_eq(&Arc::downgrade(disk))
            && self
                .audit
                .ptr_eq(&audit.map(Arc::downgrade).unwrap_or_default())
    }

    pub fn new(
        disk: &Arc<DiskTree>,
        audit: Option<&Arc<CoverageAudit>>,
        findings: &[CleanableFinding],
        mark: &str,
        folders: &mut HashMap<String, bool>,
    ) -> Self {
        let mut safe_bytes = 0;
        let mut safe_count = 0;
        let mut ancestors = HashSet::new();
        let mut marked = HashMap::new();
        for (index, finding) in findings.iter().enumerate() {
            marked.insert(finding.path.as_str(), index);
            if Self::safe_identity(disk, finding).is_some() {
                safe_bytes += finding.bytes;
                safe_count += 1;
            }
            let mut parent = disk.get(finding.node_id).parent;
            while parent != disk.root && ancestors.insert(parent) {
                parent = disk.get(parent).parent;
            }
        }
        let branches: HashMap<_, _> = ancestors
            .into_iter()
            .map(|id| (disk.full_path(id), id))
            .collect();
        let mut chart = VirtualTree::from_disk_tree(disk, disk.root, 0);
        let mut candidates = HashMap::new();
        let mut rows = Vec::new();
        let mut pending = vec![(chart.root, disk.root)];
        while let Some((parent, folder)) = pending.pop() {
            chart.attach_disk(disk, &[(folder, parent)], 1, usize::MAX, &|id| {
                disk.get(id).allocated_size
            });
            let mut children = std::mem::take(&mut chart.nodes[parent].children);
            children.sort_by_key(|&id| Reverse(chart.nodes[id].size));
            for &id in &children {
                let node = &mut chart.nodes[id];
                let path = &node.address;
                if let Some(&index) = marked.get(path.as_str()) {
                    candidates.insert(id, index);
                    node.color_key = mark.to_owned();
                } else {
                    node.color_key = "Unmarked".to_owned();
                }
                if !matches!(node.kind, VirtualNodeKind::Directory { .. }) {
                    continue;
                }
                let branch = branches.get(path).copied();
                if branch.is_some() && !folders.contains_key(path) {
                    folders.insert(path.clone(), true);
                }
                if let Some(child) = branch {
                    pending.push((id, child));
                } else if folders.get(path) == Some(&true)
                    && let Some(child) = disk.find_by_path(path)
                {
                    pending.push((id, child));
                }
            }
            chart.nodes[parent].children = children;
        }
        let mut visible = vec![(chart.root, 0)];
        while let Some((id, depth)) = visible.pop() {
            if id != chart.root {
                rows.push((id, depth - 1));
                if folders.get(&chart.nodes[id].address) != Some(&true) {
                    continue;
                }
            }
            visible.extend(
                chart
                    .children_of(id)
                    .iter()
                    .rev()
                    .map(|&child| (child, depth + 1)),
            );
        }
        Self {
            marked_bytes: findings.iter().map(|finding| finding.bytes).sum(),
            disk: Arc::downgrade(disk),
            audit: audit.map(Arc::downgrade).unwrap_or_default(),
            chart,
            rows,
            candidates,
            version: crate::browse::new_chart_version(),
            safe_bytes,
            safe_count,
        }
    }
}

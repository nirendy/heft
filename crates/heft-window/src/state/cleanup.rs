use heft_core::cleanable::CleanableFinding;
use heft_core::tree::{
    DiskTree, FileIdentity, NodeKind, VirtualNode, VirtualNodeKind, VirtualTree,
};
use heft_lenses::CoverageAudit;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::{Arc, Weak};

#[derive(Debug, Clone)]
pub struct CleanupTree {
    disk: Weak<DiskTree>,
    audit: Weak<CoverageAudit>,
    pub chart: VirtualTree,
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
        dimension: &str,
        mark: &str,
    ) -> Self {
        let mut chart = VirtualTree::from_disk_tree(disk, disk.root, 0);
        let mut marked = HashMap::new();
        let mut safe_bytes = 0;
        let mut safe_count = 0;
        if !findings.is_empty() {
            chart.nodes[0].children.push(1);
            chart.nodes.push(VirtualNode {
                id: 1,
                parent: Some(0),
                children: Vec::new(),
                label: mark.to_owned(),
                address: format!("lens://{dimension}?{dimension}={mark}"),
                size: 0,
                secondary_metric: 0.,
                item_count: findings.len() as u64,
                kind: VirtualNodeKind::DimensionBucket {
                    dimension: dimension.to_owned(),
                    mark: Some(mark.to_owned()),
                },
                color_key: mark.to_owned(),
                path_hint: None,
                marks: Default::default(),
            });
        }
        for finding in findings {
            let node = disk.get(finding.node_id);
            let mut top = node;
            while top.parent != disk.root {
                top = disk.get(top.parent);
            }
            *marked.entry(top.id).or_insert(0) += finding.bytes;
            if Self::safe_identity(disk, finding).is_some() {
                safe_bytes += finding.bytes;
                safe_count += 1;
            }
            let id = chart.nodes.len();
            chart.nodes[1].children.push(id);
            chart.nodes[1].size += finding.bytes;
            let path = finding.path.clone();
            chart.nodes.push(VirtualNode {
                id,
                parent: Some(1),
                children: Vec::new(),
                label: format!("{}/{}", disk.get(node.parent).name, node.name),
                address: path.clone(),
                size: finding.bytes,
                secondary_metric: node.logical_size as f64,
                item_count: node.file_count,
                path_hint: None,
                kind: if node.kind == NodeKind::Dir {
                    VirtualNodeKind::Directory { path }
                } else {
                    VirtualNodeKind::File { path }
                },
                color_key: mark.to_owned(),
                marks: Default::default(),
            });
        }
        let other = chart.nodes.len();
        chart.attach_disk(disk, &[(disk.root, 0)], 1, usize::MAX, &|id| {
            disk.get(id)
                .allocated_size
                .saturating_sub(marked.get(&id).copied().unwrap_or(0))
        });
        for node in &mut chart.nodes[other..] {
            node.kind = VirtualNodeKind::OtherFiles;
            node.path_hint = None;
        }
        let mut children = std::mem::take(&mut chart.nodes[0].children);
        children.sort_by_key(|&id| Reverse(chart.nodes[id].size));
        chart.nodes[0].children = children;
        Self {
            marked_bytes: marked.values().sum(),
            disk: Arc::downgrade(disk),
            audit: audit.map(Arc::downgrade).unwrap_or_default(),
            chart,
            version: crate::browse::new_chart_version(),
            safe_bytes,
            safe_count,
        }
    }
}

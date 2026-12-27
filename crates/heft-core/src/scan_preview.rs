use crate::tree::{DiskTree, NONE};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "DiskTree")]
pub struct ScanPreview(DiskTree);

impl ScanPreview {
    pub const ENV: &str = "HEFT_SCAN_PREVIEW";
    const MAX_NODES: usize = 2048;

    pub fn from_tree(tree: &DiskTree) -> Self {
        let mut out = DiskTree {
            root_path: tree.root_path.clone(),
            root: 0,
            nodes: vec![tree.get(tree.root).clone()],
        };
        let mut index = 0;
        while index < out.nodes.len() {
            let node = &mut out.nodes[index];
            node.id = index as u32;
            node.identity = None;
            let mut child = std::mem::replace(&mut node.first_child, NONE);
            let mut previous = None;
            while child != NONE && out.nodes.len() < Self::MAX_NODES {
                let id = out.nodes.len() as u32;
                if let Some(last) = previous {
                    out.get_mut(last).next_sibling = id;
                } else {
                    out.nodes[index].first_child = id;
                }
                let mut next = tree.get(child).clone();
                next.parent = index as u32;
                child = std::mem::replace(&mut next.next_sibling, NONE);
                out.nodes.push(next);
                previous = Some(id);
            }
            index += 1;
        }
        Self(out)
    }

    pub fn into_tree(self) -> DiskTree {
        self.0
    }
}

impl TryFrom<DiskTree> for ScanPreview {
    type Error = std::io::ErrorKind;

    fn try_from(tree: DiskTree) -> Result<Self, Self::Error> {
        let invalid = std::io::ErrorKind::InvalidData;
        if tree.root != 0 || tree.nodes.is_empty() || tree.nodes.len() > Self::MAX_NODES {
            return Err(invalid);
        }
        let mut next = 1;
        for (index, node) in tree.nodes.iter().enumerate() {
            if node.id as usize != index || node.identity.is_some() || index >= next {
                return Err(invalid);
            }
            let mut child = node.first_child;
            while child != NONE {
                let entry = tree.nodes.get(next).ok_or(invalid)?;
                if child as usize != next || entry.parent != node.id {
                    return Err(invalid);
                }
                next += 1;
                child = entry.next_sibling;
            }
        }
        Ok(Self(tree))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileIdentity {
    device: u64,
    inode: std::num::NonZeroU64,
    changed_ns: i64,
}

impl std::fmt::Display for FileIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}-{}-{}", self.device, self.inode, self.changed_ns)
    }
}

impl std::str::FromStr for FileIdentity {
    type Err = std::num::ParseIntError;

    fn from_str(token: &str) -> Result<Self, Self::Err> {
        let mut parts = token.trim().splitn(3, '-');
        let mut next = || parts.next().unwrap_or_default();
        Ok(Self {
            device: next().parse()?,
            inode: next().parse()?,
            changed_ns: next().parse()?,
        })
    }
}

impl FileIdentity {
    pub fn same_file(self, other: Self) -> bool {
        self.device == other.device && self.inode == other.inode
    }

    pub fn same_device(self, other: Self) -> bool {
        self.device == other.device
    }
    #[cfg(unix)]
    pub fn observe(meta: &std::fs::Metadata) -> Option<Self> {
        (!meta.is_symlink()).then(|| Self::observe_or_link(meta))?
    }

    #[cfg(unix)]
    pub fn observe_or_link(meta: &std::fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        if !meta.is_dir() && !meta.is_file() && !meta.is_symlink() {
            return None;
        }
        Some(Self {
            device: meta.dev(),
            inode: std::num::NonZeroU64::new(meta.ino())?,
            changed_ns: meta
                .ctime()
                .checked_mul(1_000_000_000)?
                .checked_add(meta.ctime_nsec())?,
        })
    }

    #[cfg(not(unix))]
    pub fn observe(_: &std::fs::Metadata) -> Option<Self> {
        None
    }

    #[cfg(not(unix))]
    pub fn observe_or_link(_: &std::fs::Metadata) -> Option<Self> {
        None
    }
}

pub struct EntryStats {
    pub logical_size: u64,
    pub allocated_size: u64,
    pub file_count: u64,
    pub mtime: i64,
}
use crate::AmountUnit;
use crate::format::normalize_path;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub type NodeId = u32;
pub const NONE: NodeId = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Dir,
    File,
    SmallFiles,
    Mount,
    Link,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskNode {
    pub id: NodeId,
    pub parent: NodeId,
    pub first_child: NodeId,
    pub next_sibling: NodeId,
    pub name: String,
    pub kind: NodeKind,
    pub logical_size: u64,
    pub allocated_size: u64,
    pub file_count: u64,
    pub mtime: i64,
    pub flags: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<FileIdentity>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskTree {
    pub root_path: String,
    pub nodes: Vec<DiskNode>,
    pub root: NodeId,
}

impl DiskTree {
    pub fn new(root_path: impl Into<String>) -> Self {
        let root_path = normalize_path(&root_path.into());
        let root_name = if root_path == "/" {
            "/".to_string()
        } else {
            root_path
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("/")
                .to_string()
        };
        let root_node = DiskNode {
            id: 0,
            parent: NONE,
            first_child: NONE,
            next_sibling: NONE,
            name: root_name,
            kind: NodeKind::Dir,
            logical_size: 0,
            allocated_size: 0,
            file_count: 0,
            mtime: 0,
            flags: 0,
            identity: None,
        };
        Self {
            root_path,
            nodes: vec![root_node],
            root: 0,
        }
    }

    pub fn root(&self) -> NodeId {
        self.root
    }

    pub fn get(&self, id: NodeId) -> &DiskNode {
        &self.nodes[id as usize]
    }

    pub fn get_mut(&mut self, id: NodeId) -> &mut DiskNode {
        &mut self.nodes[id as usize]
    }

    pub fn add_child(
        &mut self,
        parent: NodeId,
        name: String,
        kind: NodeKind,
        input: EntryStats,
    ) -> NodeId {
        let EntryStats {
            logical_size,
            allocated_size,
            file_count,
            mtime,
        } = input;
        let id = self.nodes.len() as NodeId;
        let first_child = self.nodes[parent as usize].first_child;
        self.nodes.push(DiskNode {
            id,
            parent,
            first_child: NONE,
            next_sibling: first_child,
            name,
            kind,
            logical_size,
            allocated_size,
            file_count,
            mtime,
            flags: 0,
            identity: None,
        });
        self.nodes[parent as usize].first_child = id;
        id
    }

    pub fn children(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut cur = self.nodes[id as usize].first_child;
        while cur != NONE {
            out.push(cur);
            cur = self.nodes[cur as usize].next_sibling;
        }
        out
    }

    pub fn full_path(&self, id: NodeId) -> String {
        if id == self.root {
            return self.root_path.clone();
        }
        let mut parts = Vec::new();
        let mut cur = id;
        while cur != NONE && cur != self.root {
            parts.push(self.nodes[cur as usize].name.as_str());
            cur = self.nodes[cur as usize].parent;
        }
        parts.reverse();
        if self.root_path == "/" {
            format!("/{}", parts.join("/"))
        } else {
            format!("{}/{}", self.root_path, parts.join("/"))
        }
    }

    pub fn finalize_sizes(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        let mut order = Vec::with_capacity(self.nodes.len());
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            order.push(id);
            let mut c = self.nodes[id as usize].first_child;
            while c != NONE {
                stack.push(c);
                c = self.nodes[c as usize].next_sibling;
            }
        }
        for &id in order.iter().rev() {
            let first = self.nodes[id as usize].first_child;
            if first == NONE {
                continue;
            }
            let mut children = Vec::new();
            let mut cur = first;
            let mut sum_alloc = 0u64;
            let mut sum_logic = 0u64;
            let mut sum_files = 0u64;
            while cur != NONE {
                children.push(cur);
                sum_alloc = sum_alloc.saturating_add(self.nodes[cur as usize].allocated_size);
                sum_logic = sum_logic.saturating_add(self.nodes[cur as usize].logical_size);
                sum_files = sum_files.saturating_add(self.nodes[cur as usize].file_count);
                cur = self.nodes[cur as usize].next_sibling;
            }
            self.nodes[id as usize].allocated_size = sum_alloc;
            self.nodes[id as usize].logical_size = sum_logic;
            self.nodes[id as usize].file_count = sum_files;

            children.sort_by(|&a, &b| {
                self.nodes[b as usize]
                    .allocated_size
                    .cmp(&self.nodes[a as usize].allocated_size)
                    .then_with(|| {
                        self.nodes[a as usize]
                            .name
                            .cmp(&self.nodes[b as usize].name)
                    })
            });
            for idx in 0..children.len() {
                let next = if idx + 1 < children.len() {
                    children[idx + 1]
                } else {
                    NONE
                };
                self.nodes[children[idx] as usize].next_sibling = next;
            }
            self.nodes[id as usize].first_child = children[0];
        }
    }

    pub fn total_bytes(&self) -> u64 {
        self.nodes
            .get(self.root as usize)
            .map_or(0, |n| n.allocated_size)
    }

    pub fn total_files(&self) -> u64 {
        self.nodes
            .get(self.root as usize)
            .map_or(0, |n| n.file_count)
    }

    pub fn largest_files(&self, limit: usize) -> Vec<(NodeId, String, u64)> {
        let mut files: Vec<(NodeId, String, u64)> = self
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::File) && n.allocated_size > 0)
            .map(|n| (n.id, self.full_path(n.id), n.allocated_size))
            .collect();
        files.sort_by_key(|b| std::cmp::Reverse(b.2));
        files.truncate(limit);
        files
    }

    pub fn search_paths(&self, query: &str, limit: usize) -> Vec<(NodeId, String, u64, NodeKind)> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut matches: Vec<(NodeId, String, u64, NodeKind)> = self
            .nodes
            .iter()
            .filter(|n| n.id != self.root && !n.name.is_empty())
            .filter_map(|n| {
                let p = self.full_path(n.id);
                if p.to_lowercase().contains(&q) {
                    Some((n.id, p, n.allocated_size, n.kind))
                } else {
                    None
                }
            })
            .collect();
        matches.sort_by_key(|b| std::cmp::Reverse(b.2));
        matches.truncate(limit);
        matches
    }

    pub fn identity_at(&self, path: &str) -> Option<FileIdentity> {
        let node = self.get(self.find_by_path(path)?);
        match node.kind {
            NodeKind::File | NodeKind::Dir => node.identity,
            _ => None,
        }
    }

    pub fn find_by_path(&self, path: &str) -> Option<NodeId> {
        let target = normalize_path(path);
        if target == self.root_path {
            return Some(self.root);
        }
        let rel = if self.root_path == "/" {
            target.strip_prefix('/')?
        } else {
            target.strip_prefix(&self.root_path)?.strip_prefix('/')?
        };
        let mut cur = self.root;
        for seg in rel.split('/').filter(|s| !s.is_empty()) {
            let mut child = self.nodes[cur as usize].first_child;
            let mut found = NONE;
            while child != NONE {
                if self.nodes[child as usize].name == seg {
                    found = child;
                    break;
                }
                child = self.nodes[child as usize].next_sibling;
            }
            if found == NONE {
                return None;
            }
            cur = found;
        }
        Some(cur)
    }

    pub fn covers(&self, path: &str) -> bool {
        self.steps_to(path).is_some_and(|steps| !steps.is_empty())
    }

    fn steps_to(&self, path: &str) -> Option<Vec<String>> {
        let path = normalize_path(path);
        let rest = path.strip_prefix(self.root_path.trim_end_matches('/'))?;
        if !rest.is_empty() && !rest.starts_with('/') {
            return None;
        }
        let names = rest.split('/').filter(|name| !name.is_empty());
        Some(names.map(str::to_owned).collect())
    }

    pub fn graft(&mut self, part: &DiskTree) -> bool {
        let Some(steps) = self.steps_to(&part.root_path) else {
            return false;
        };
        let mut place = self.root;
        for name in steps {
            let mut below = self.children(place).into_iter();
            let known = below.find(|&id| self.get(id).name == name);
            place = known.unwrap_or_else(|| {
                let empty = EntryStats {
                    logical_size: 0,
                    allocated_size: 0,
                    file_count: 0,
                    mtime: 0,
                };
                self.add_child(place, name, NodeKind::Dir, empty)
            });
        }
        let source = part.get(part.root);
        let node = self.get_mut(place);
        node.kind = NodeKind::Dir;
        node.identity = source.identity;
        node.mtime = source.mtime;
        node.first_child = NONE;
        node.allocated_size = source.allocated_size;
        node.logical_size = source.logical_size;
        node.file_count = source.file_count;
        let mut incoming: std::collections::HashSet<_> = part
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::File && n.allocated_size > 0)
            .filter_map(|n| n.identity)
            .collect();
        let mut retained = vec![self.root];
        while let Some(id) = retained.pop() {
            let node = self.get(id);
            if node.kind == NodeKind::File
                && node.allocated_size > 0
                && let Some(identity) = node.identity
            {
                incoming.remove(&identity);
            }
            if node.first_child != NONE {
                retained.extend(self.children(id));
            }
        }
        let mut pending = vec![(part.root, place)];
        while let Some((from, to)) = pending.pop() {
            for child in part.children(from) {
                let copy = part.get(child).clone();
                let stats = EntryStats {
                    logical_size: copy.logical_size,
                    allocated_size: if copy.kind == NodeKind::File
                        && copy.allocated_size > 0
                        && copy
                            .identity
                            .is_some_and(|identity| !incoming.remove(&identity))
                    {
                        0
                    } else {
                        copy.allocated_size
                    },
                    file_count: copy.file_count,
                    mtime: copy.mtime,
                };
                let id = self.add_child(to, copy.name, copy.kind, stats);
                self.get_mut(id).identity = copy.identity;
                pending.push((child, id));
            }
        }
        self.drop_detached();
        self.finalize_sizes();
        true
    }

    fn drop_detached(&mut self) {
        let mut order = vec![self.root];
        let mut next = 0;
        while next < order.len() {
            order.extend(self.children(order[next]));
            next += 1;
        }
        let mut new_id = vec![NONE; self.nodes.len()];
        for (id, &old) in order.iter().enumerate() {
            new_id[old as usize] = id as NodeId;
        }
        let moved = |id: NodeId| new_id.get(id as usize).copied().unwrap_or(NONE);
        self.nodes = order
            .iter()
            .map(|&old| {
                let node = self.get(old).clone();
                DiskNode {
                    id: moved(old),
                    parent: moved(node.parent),
                    first_child: moved(node.first_child),
                    next_sibling: moved(node.next_sibling),
                    ..node
                }
            })
            .collect();
        self.root = 0;
    }

    pub fn forget(&mut self, path: &str) -> bool {
        let Some(gone) = self.find_by_path(path).filter(|&id| id != self.root) else {
            return false;
        };
        self.detach(gone);
        let mut pending = vec![gone];
        while let Some(id) = pending.pop() {
            pending.extend(self.children(id));
            let node = &mut self.nodes[id as usize];
            node.name.clear();
            node.allocated_size = 0;
            node.logical_size = 0;
            node.file_count = 0;
        }
        true
    }

    fn detach(&mut self, id: NodeId) {
        self.unlink(id);
        let DiskNode {
            parent,
            allocated_size,
            logical_size,
            file_count,
            ..
        } = self.nodes[id as usize];
        let mut above = parent;
        while above != NONE {
            let node = &mut self.nodes[above as usize];
            node.allocated_size = node.allocated_size.saturating_sub(allocated_size);
            node.logical_size = node.logical_size.saturating_sub(logical_size);
            node.file_count = node.file_count.saturating_sub(file_count);
            above = node.parent;
        }
    }

    fn attach(&mut self, id: NodeId, parent: NodeId) {
        self.link(id, parent);
        let DiskNode {
            allocated_size,
            logical_size,
            file_count,
            ..
        } = self.nodes[id as usize];
        let mut above = parent;
        while above != NONE {
            let node = &mut self.nodes[above as usize];
            node.allocated_size = node.allocated_size.saturating_add(allocated_size);
            node.logical_size = node.logical_size.saturating_add(logical_size);
            node.file_count = node.file_count.saturating_add(file_count);
            above = node.parent;
        }
    }

    fn unlink(&mut self, id: NodeId) {
        let DiskNode {
            parent,
            next_sibling,
            ..
        } = self.nodes[id as usize];
        if self.nodes[parent as usize].first_child == id {
            self.nodes[parent as usize].first_child = next_sibling;
            return;
        }
        let mut before = self.nodes[parent as usize].first_child;
        while self.nodes[before as usize].next_sibling != id {
            before = self.nodes[before as usize].next_sibling;
        }
        self.nodes[before as usize].next_sibling = next_sibling;
    }

    fn link(&mut self, id: NodeId, parent: NodeId) {
        let size = self.nodes[id as usize].allocated_size;
        let mut before = NONE;
        let mut after = self.nodes[parent as usize].first_child;
        while after != NONE && self.nodes[after as usize].allocated_size >= size {
            before = after;
            after = self.nodes[after as usize].next_sibling;
        }
        if before == NONE {
            self.nodes[parent as usize].first_child = id;
        } else {
            self.nodes[before as usize].next_sibling = id;
        }
        self.nodes[id as usize].parent = parent;
        self.nodes[id as usize].next_sibling = after;
    }

    fn reorder_above(&mut self, mut id: NodeId) {
        while id != self.root {
            let parent = self.nodes[id as usize].parent;
            self.unlink(id);
            self.link(id, parent);
            id = parent;
        }
    }

    fn folder_for(&self, path: &str) -> Option<(NodeId, String)> {
        let (folder, name) = path.rsplit_once('/')?;
        let folder = self.find_by_path(if folder.is_empty() { "/" } else { folder })?;
        let is_folder = self.get(folder).kind == NodeKind::Dir;
        (is_folder && !name.is_empty()).then(|| (folder, name.to_owned()))
    }

    pub fn relocate(&mut self, from: &str, to: &str) -> bool {
        let above_root = self.root_path.strip_prefix(from);
        if let Some(rest) = above_root.filter(|rest| rest.is_empty() || rest.starts_with('/')) {
            let moved = DiskTree::new(format!("{to}{rest}"));
            self.nodes[self.root as usize].name = moved.nodes[0].name.clone();
            self.root_path = moved.root_path;
            return true;
        }
        let Some(id) = self.find_by_path(from) else {
            return false;
        };
        let Some((folder, name)) = self.folder_for(to) else {
            self.forget(from);
            return false;
        };
        let left = self.get(id).parent;
        self.detach(id);
        let node = self.get_mut(id);
        node.name = name;
        node.identity = None;
        self.attach(id, folder);
        self.reorder_above(left);
        self.reorder_above(folder);
        true
    }

    pub fn add_empty_folder(&mut self, path: &str) -> bool {
        let place = self.folder_for(path);
        let Some((folder, name)) = place.filter(|_| self.find_by_path(path).is_none()) else {
            return false;
        };
        let empty = EntryStats {
            logical_size: 0,
            allocated_size: 0,
            file_count: 0,
            mtime: 0,
        };
        let id = self.add_child(folder, name, NodeKind::Dir, empty);
        self.reorder_above(id);
        true
    }

    pub fn compact(&self, max_nodes: usize) -> DiskTree {
        if self.nodes.len() <= max_nodes {
            return self.clone();
        }
        use std::cmp::Ordering;
        use std::collections::BinaryHeap;

        #[derive(Eq, PartialEq)]
        struct Item {
            priority_band: u8,
            size: u64,
            src_id: NodeId,
            dst_id: NodeId,
            depth: usize,
        }
        impl Ord for Item {
            fn cmp(&self, other: &Self) -> Ordering {
                self.priority_band
                    .cmp(&other.priority_band)
                    .then_with(|| self.size.cmp(&other.size))
                    .then_with(|| other.depth.cmp(&self.depth))
            }
        }
        impl PartialOrd for Item {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }

        let mut out = DiskTree::new(&self.root_path);
        let root_node = self.get(self.root);
        out.nodes[0].logical_size = root_node.logical_size;
        out.nodes[0].allocated_size = root_node.allocated_size;
        out.nodes[0].file_count = root_node.file_count;

        let mut heap = BinaryHeap::new();
        heap.push(Item {
            priority_band: 1,
            size: root_node.allocated_size,
            src_id: self.root,
            dst_id: out.root,
            depth: 0,
        });

        while let Some(Item {
            src_id,
            dst_id,
            depth,
            ..
        }) = heap.pop()
        {
            if depth >= 14 || (depth > 2 && out.nodes.len() >= max_nodes) {
                continue;
            }
            let children = self.children(src_id);
            let keep_limit = match depth {
                0..=1 => 64,
                2..=3 => 32,
                _ => 16,
            };
            let mut small_alloc = 0u64;
            let mut small_logic = 0u64;
            let mut small_files = 0u64;

            for (idx, &cid) in children.iter().enumerate() {
                let c = self.get(cid);
                let over_cap = idx >= keep_limit || (depth > 2 && out.nodes.len() >= max_nodes);
                if over_cap {
                    small_alloc = small_alloc.saturating_add(c.allocated_size);
                    small_logic = small_logic.saturating_add(c.logical_size);
                    small_files = small_files.saturating_add(c.file_count.max(1));
                    continue;
                }
                let new_id = out.add_child(
                    dst_id,
                    c.name.clone(),
                    c.kind,
                    EntryStats {
                        logical_size: c.logical_size,
                        allocated_size: c.allocated_size,
                        file_count: c.file_count,
                        mtime: c.mtime,
                    },
                );
                out.get_mut(new_id).identity = c.identity;
                if matches!(c.kind, NodeKind::Dir | NodeKind::Mount)
                    && c.first_child != NONE
                    && (depth < 2 || out.nodes.len() < max_nodes)
                {
                    heap.push(Item {
                        priority_band: if depth < 2 { 1 } else { 0 },
                        size: c.allocated_size,
                        src_id: cid,
                        dst_id: new_id,
                        depth: depth + 1,
                    });
                }
            }
            if small_alloc > 0 || small_files > 0 {
                out.add_child(
                    dst_id,
                    format!("({small_files} smaller items)"),
                    NodeKind::SmallFiles,
                    EntryStats {
                        logical_size: small_logic,
                        allocated_size: small_alloc,
                        file_count: small_files,
                        mtime: 0,
                    },
                );
            }
        }

        let mut stack = vec![(self.root, out.root)];
        while let Some((sid, did)) = stack.pop() {
            if out.nodes[did as usize].first_child == NONE {
                out.nodes[did as usize].allocated_size = self.get(sid).allocated_size;
                out.nodes[did as usize].logical_size = self.get(sid).logical_size;
                out.nodes[did as usize].file_count = self.get(sid).file_count;
            } else {
                let s_kids = self.children(sid);
                let d_kids = out.children(did);
                for d_cid in d_kids {
                    let d_name = out.nodes[d_cid as usize].name.clone();
                    if let Some(&s_cid) = s_kids.iter().find(|&&sc| self.get(sc).name == d_name) {
                        stack.push((s_cid, d_cid));
                    }
                }
            }
        }
        out.finalize_sizes();
        out
    }
}

pub type VirtualNodeId = usize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum VirtualNodeKind {
    Root,
    DimensionBucket {
        dimension: String,
        mark: Option<String>,
    },
    Directory {
        path: String,
    },
    File {
        path: String,
    },
    ProcessGroup {
        name: String,
    },
    Process {
        pid: u32,
    },
    OtherFiles,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VirtualNode {
    pub id: VirtualNodeId,
    pub parent: Option<VirtualNodeId>,
    pub children: Vec<VirtualNodeId>,
    pub label: String,
    pub address: String,
    pub size: u64,
    pub secondary_metric: f64,
    pub item_count: u64,
    pub kind: VirtualNodeKind,
    pub color_key: String,
    pub path_hint: Option<String>,
    pub marks: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VirtualTree {
    pub root: VirtualNodeId,
    pub nodes: Vec<VirtualNode>,
    pub unit_label: String,
    pub unit: AmountUnit,
}

impl VirtualTree {
    pub fn get(&self, id: VirtualNodeId) -> Option<&VirtualNode> {
        self.nodes.get(id)
    }

    pub fn children_of(&self, id: VirtualNodeId) -> &[VirtualNodeId] {
        self.nodes
            .get(id)
            .map(|n| n.children.as_slice())
            .unwrap_or(&[])
    }

    pub fn path_to_root(&self, mut id: VirtualNodeId) -> Vec<VirtualNodeId> {
        let mut chain = Vec::new();
        while let Some(node) = self.nodes.get(id) {
            chain.push(id);
            if let Some(p) = node.parent {
                id = p;
            } else {
                break;
            }
        }
        chain.reverse();
        chain
    }

    pub fn find_by_address(&self, address: &str) -> Option<VirtualNodeId> {
        self.nodes.iter().position(|n| n.address == address)
    }

    pub fn from_disk_tree(tree: &DiskTree, root_id: NodeId, max_depth: usize) -> Self {
        let mut vnodes = Vec::new();
        let root_disk = tree.get(root_id);
        let root_path = tree.full_path(root_id);
        let root_label = if root_path == "/" {
            "/".to_string()
        } else {
            root_disk.name.clone()
        };
        vnodes.push(VirtualNode {
            id: 0,
            parent: None,
            children: Vec::new(),
            label: root_label,
            address: root_path.clone(),
            size: root_disk.allocated_size,
            secondary_metric: root_disk.logical_size as f64,
            item_count: root_disk.file_count,
            kind: VirtualNodeKind::Directory {
                path: root_path.clone(),
            },
            color_key: root_path,
            path_hint: Some(tree.full_path(root_id)),
            marks: BTreeMap::new(),
        });

        let whole = |id: NodeId| tree.get(id).allocated_size;
        expand_subtree(
            tree,
            &mut vnodes,
            &[(root_id, 0)],
            max_depth,
            30_000,
            &whole,
        );

        Self {
            root: 0,
            nodes: vnodes,
            unit_label: "Bytes".to_string(),
            unit: AmountUnit::Bytes,
        }
    }

    pub fn attach_disk(
        &mut self,
        tree: &DiskTree,
        folders: &[(NodeId, VirtualNodeId)],
        levels: usize,
        most_nodes: usize,
        measure: &dyn Fn(NodeId) -> u64,
    ) {
        expand_subtree(tree, &mut self.nodes, folders, levels, most_nodes, measure);
    }
}

fn expand_subtree(
    tree: &DiskTree,
    vnodes: &mut Vec<VirtualNode>,
    folders: &[(NodeId, VirtualNodeId)],
    max_depth: usize,
    max_new_nodes: usize,
    measure: &dyn Fn(NodeId) -> u64,
) {
    use std::cmp::Ordering;
    use std::collections::BinaryHeap;

    #[derive(Eq, PartialEq)]
    struct Frontier {
        priority_band: u8,
        size: u64,
        disk_id: NodeId,
        vid: VirtualNodeId,
        depth: usize,
    }
    impl Ord for Frontier {
        fn cmp(&self, other: &Self) -> Ordering {
            self.priority_band
                .cmp(&other.priority_band)
                .then_with(|| self.size.cmp(&other.size))
                .then_with(|| other.depth.cmp(&self.depth))
        }
    }
    impl PartialOrd for Frontier {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }

    let start_len = vnodes.len();
    let mut heap = BinaryHeap::new();
    heap.extend(folders.iter().map(|&(disk_id, vid)| Frontier {
        priority_band: 1,
        size: measure(disk_id),
        disk_id,
        vid,
        depth: 0,
    }));

    while let Some(Frontier {
        disk_id,
        vid,
        depth,
        ..
    }) = heap.pop()
    {
        let is_full = vnodes.len().saturating_sub(start_len) >= max_new_nodes;
        if depth >= max_depth || (depth > 2 && is_full) {
            continue;
        }
        let children = tree.children(disk_id);
        for child_id in children {
            let c = tree.get(child_id);
            let size = measure(child_id);
            if size == 0 && (c.kind == NodeKind::File || c.allocated_size > 0) {
                continue;
            }
            let full_path = tree.full_path(child_id);
            let is_dir = matches!(c.kind, NodeKind::Dir | NodeKind::Mount);
            let has_disk_kids = is_dir && c.first_child != NONE;
            let kind = match c.kind {
                NodeKind::Dir | NodeKind::Mount => VirtualNodeKind::Directory {
                    path: full_path.clone(),
                },
                NodeKind::SmallFiles => VirtualNodeKind::OtherFiles,
                NodeKind::File | NodeKind::Link => VirtualNodeKind::File {
                    path: full_path.clone(),
                },
            };
            let child_vid = vnodes.len();
            vnodes.push(VirtualNode {
                id: child_vid,
                parent: Some(vid),
                children: Vec::new(),
                label: c.name.clone(),
                address: full_path.clone(),
                size,
                secondary_metric: c.logical_size as f64,
                item_count: c.file_count.max(1),
                kind,
                color_key: c.name.clone(),
                path_hint: Some(full_path),
                marks: BTreeMap::new(),
            });
            vnodes[vid].children.push(child_vid);
            if has_disk_kids {
                heap.push(Frontier {
                    priority_band: if depth < 2 { 1 } else { 0 },
                    size,
                    disk_id: child_id,
                    vid: child_vid,
                    depth: depth + 1,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_identity_survives_a_round_trip_as_a_token() {
        for changed_ns in [0, 1_797_997_355, -5] {
            let identity = FileIdentity {
                device: 16_777_234,
                inode: std::num::NonZeroU64::new(42).unwrap(),
                changed_ns,
            };
            assert_eq!(identity.to_string().parse(), Ok(identity));
        }
        for wrong in ["", "1-2", "1-0-3", "{}"] {
            assert!(wrong.parse::<FileIdentity>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn forgetting_a_folder_updates_every_total_above_it() {
        let stats = |size: u64| EntryStats {
            logical_size: size,
            allocated_size: size,
            file_count: u64::from(size > 0),
            mtime: 0,
        };
        let mut tree = DiskTree::new("/work");
        let app = tree.add_child(0, "app".into(), NodeKind::Dir, stats(0));
        for (name, size) in [("a", 40), ("b", 30), ("c", 20)] {
            let folder = tree.add_child(app, name.into(), NodeKind::Dir, stats(0));
            tree.add_child(folder, "data".into(), NodeKind::File, stats(size));
        }
        tree.finalize_sizes();
        assert!(tree.forget("/work/app/b"));
        assert_eq!((tree.total_bytes(), tree.total_files()), (60, 2));
        assert!(tree.forget("/work/app/a"));
        assert_eq!(tree.total_bytes(), 20);
        assert_eq!(tree.find_by_path("/work/app/b/data"), None);
        assert!(tree.find_by_path("/work/app/c/data").is_some());
        assert_eq!(tree.largest_files(9).len(), 1);
        assert_eq!(tree.search_paths("data", 9).len(), 1);
        assert!(!tree.forget("/work/app/b"));
        assert!(!tree.forget("/work"));
    }

    #[test]
    fn moved_entries_keep_their_sizes_and_every_total_follows() {
        let stats = |size: u64| EntryStats {
            logical_size: size,
            allocated_size: size,
            file_count: u64::from(size > 0),
            mtime: 0,
        };
        let mut tree = DiskTree::new("/work");
        for (name, size) in [("a", 40), ("b", 30), ("c", 20)] {
            let folder = tree.add_child(0, name.into(), NodeKind::Dir, stats(0));
            tree.add_child(folder, "data".into(), NodeKind::File, stats(size));
        }
        tree.finalize_sizes();
        let bytes = |tree: &DiskTree, path: &str| {
            tree.find_by_path(path)
                .map(|id| tree.get(id).allocated_size)
        };
        let names = |tree: &DiskTree, path: &str| {
            let children = tree.children(tree.find_by_path(path).unwrap());
            let names = children.iter().map(|&id| tree.get(id).name.clone());
            names.collect::<Vec<_>>()
        };
        assert!(tree.relocate("/work/b", "/work/z"));
        assert_eq!(names(&tree, "/work"), ["a", "z", "c"]);
        assert_eq!(bytes(&tree, "/work/z/data"), Some(30));
        assert_eq!(bytes(&tree, "/work/b"), None);
        assert!(tree.relocate("/work/a", "/work/c/a"));
        assert_eq!(names(&tree, "/work"), ["c", "z"]);
        assert_eq!(names(&tree, "/work/c"), ["a", "data"]);
        assert_eq!(bytes(&tree, "/work/c"), Some(60));
        assert_eq!((tree.total_bytes(), tree.total_files()), (90, 3));

        assert!(tree.add_empty_folder("/work/c/new"));
        assert!(!tree.add_empty_folder("/work/c/new"));
        assert!(!tree.add_empty_folder("/elsewhere/new"));
        assert_eq!(names(&tree, "/work/c"), ["a", "data", "new"]);
        assert_eq!(tree.total_bytes(), 90);

        assert!(!tree.relocate("/work/z", "/elsewhere/z"));
        assert_eq!((tree.total_bytes(), tree.total_files()), (60, 2));
        assert!(tree.relocate("/work", "/renamed"));
        assert_eq!(bytes(&tree, "/renamed/c/a/data"), Some(40));
        assert_eq!(tree.get(tree.root()).name, "renamed");
    }

    #[test]
    fn a_new_scan_of_one_folder_replaces_only_that_folder() {
        let stats = |size: u64| EntryStats {
            logical_size: size,
            allocated_size: size,
            file_count: u64::from(size > 0),
            mtime: 0,
        };
        let mut tree = DiskTree::new("/work");
        for (name, size) in [("a", 40), ("b", 30)] {
            let folder = tree.add_child(0, name.into(), NodeKind::Dir, stats(0));
            tree.add_child(folder, "old".into(), NodeKind::File, stats(size));
        }
        tree.finalize_sizes();
        let mut part = DiskTree::new("/work/a");
        let deep = part.add_child(0, "deep".into(), NodeKind::Dir, stats(0));
        part.add_child(deep, "new".into(), NodeKind::File, stats(7));
        part.finalize_sizes();
        assert!(tree.graft(&part));
        assert_eq!((tree.total_bytes(), tree.total_files()), (37, 2));
        assert_eq!(tree.find_by_path("/work/a/old"), None);
        let new = tree.find_by_path("/work/a/deep/new").unwrap();
        assert_eq!(tree.full_path(new), "/work/a/deep/new");
        assert!(tree.find_by_path("/work/b/old").is_some());
        assert_eq!(tree.search_paths("old", 9).len(), 1);
        assert_eq!(tree.nodes.len(), 6);

        let mut fresh = DiskTree::new("/work/c/inner");
        fresh.add_child(0, "file".into(), NodeKind::File, stats(5));
        fresh.finalize_sizes();
        assert!(tree.covers("/work/c/inner") && !tree.covers("/work") && !tree.covers("/works"));
        assert!(tree.graft(&fresh));
        assert_eq!(tree.total_bytes(), 42);
        assert!(tree.find_by_path("/work/c/inner/file").is_some());
        assert!(!tree.graft(&DiskTree::new("/elsewhere")));
    }

    #[test]
    fn test_disk_tree_rollup_and_virtual_tree() {
        let mut tree = DiskTree::new("/tmp/root");
        let src = tree.add_child(
            0,
            "src".into(),
            NodeKind::Dir,
            EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        let target = tree.add_child(
            0,
            "target".into(),
            NodeKind::Dir,
            EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        tree.add_child(
            src,
            "main.rs".into(),
            NodeKind::File,
            EntryStats {
                logical_size: 100,
                allocated_size: 4096,
                file_count: 1,
                mtime: 0,
            },
        );
        tree.add_child(
            target,
            "app.bin".into(),
            NodeKind::File,
            EntryStats {
                logical_size: 50_000,
                allocated_size: 65_536,
                file_count: 1,
                mtime: 0,
            },
        );
        tree.finalize_sizes();

        assert_eq!(tree.total_bytes(), 69_632);
        assert_eq!(tree.total_files(), 2);
        let children = tree.children(0);
        assert_eq!(tree.get(children[0]).name, "target");
        assert_eq!(tree.find_by_path("/tmp/root/src/main.rs"), Some(3));

        let vtree = VirtualTree::from_disk_tree(&tree, 0, 8);
        assert_eq!(vtree.nodes[0].size, 69_632);
        assert_eq!(vtree.nodes[0].children.len(), 2);

        let compacted = tree.compact(2);
        assert_eq!(compacted.total_bytes(), 69_632);
    }

    #[test]
    fn test_compact_preserves_siblings_and_lazy_expand() {
        let mut tree = DiskTree::new("/home/user");
        let big = tree.add_child(
            0,
            "Library".into(),
            NodeKind::Dir,
            EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        for i in 0..20 {
            let sub = tree.add_child(
                big,
                format!("cache_{i}"),
                NodeKind::Dir,
                EntryStats {
                    logical_size: 0,
                    allocated_size: 0,
                    file_count: 0,
                    mtime: 0,
                },
            );
            tree.add_child(
                sub,
                "blob.bin".into(),
                NodeKind::File,
                EntryStats {
                    logical_size: 10_000,
                    allocated_size: 10_000,
                    file_count: 1,
                    mtime: 0,
                },
            );
        }
        let small = tree.add_child(
            0,
            ".local".into(),
            NodeKind::Dir,
            EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        let share = tree.add_child(
            small,
            "share".into(),
            NodeKind::Dir,
            EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        let deep = tree.add_child(
            share,
            "mise".into(),
            NodeKind::Dir,
            EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        tree.add_child(
            deep,
            "tool".into(),
            NodeKind::File,
            EntryStats {
                logical_size: 4096,
                allocated_size: 4096,
                file_count: 1,
                mtime: 0,
            },
        );
        tree.finalize_sizes();

        let compacted = tree.compact(10);
        let local_id = compacted.find_by_path("/home/user/.local").unwrap();
        assert!(!compacted.children(local_id).is_empty());

        let mut vtree = VirtualTree::from_disk_tree(&tree, 0, 1);
        let local_vid = vtree.find_by_address("/home/user/.local").unwrap();
        assert!(vtree.nodes[local_vid].children.is_empty());
        let half = |id: NodeId| tree.get(id).allocated_size / 2;
        let folder = tree.find_by_path("/home/user/.local").unwrap();
        vtree.attach_disk(&tree, &[(folder, local_vid)], 3, 100, &half);
        let share = vtree.find_by_address("/home/user/.local/share").unwrap();
        assert_eq!(vtree.nodes[share].size, 2048);
        assert!(
            vtree
                .find_by_address("/home/user/.local/share/mise/tool")
                .is_some()
        );
    }
}

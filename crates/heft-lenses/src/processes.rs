use crate::{LensFilters, LensRoute, passes, project::encode_lens_address};
use heft_core::Resource;
use heft_core::resources::ProcessInfo;
use heft_core::tree::{VirtualNode, VirtualNodeKind, VirtualTree};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessGrouping {
    List,
    #[default]
    Apps,
    Tree,
    Name,
}

type Marks = BTreeMap<String, String>;

impl ProcessGrouping {
    pub fn project(
        self,
        processes: &[ProcessInfo],
        route: &LensRoute,
        resource: Resource,
        classify: impl Fn(&ProcessInfo) -> Marks,
        include: impl Fn(&ProcessInfo, &Marks) -> bool,
    ) -> VirtualTree {
        let mut atoms: Vec<_> = processes
            .iter()
            .filter_map(|p| {
                let marks = classify(p);
                if !passes(&route.filters, &marks) {
                    return None;
                }
                let matched = include(p, &marks);
                (matched || self == Self::Tree).then(|| Atom {
                    p,
                    marks,
                    matched,
                    size: resource.used_by(p),
                })
            })
            .collect();
        let mut nodes = Vec::new();
        let root = group(
            &mut nodes,
            None,
            VirtualNodeKind::Root,
            if route.arrange.is_empty() {
                "All Processes".into()
            } else {
                format!("Processes: {}", route.arrange.join(" → "))
            },
            encode_lens_address(&route.filters, &route.arrange),
        );
        self.partition(&mut nodes, root, &mut atoms, &route.arrange, &route.filters);
        VirtualTree {
            root,
            nodes,
            unit_label: resource.label().into(),
            unit: resource.unit(),
        }
    }

    fn partition(
        self,
        nodes: &mut Vec<VirtualNode>,
        parent: usize,
        atoms: &mut [Atom<'_>],
        dimensions: &[String],
        filters: &LensFilters,
    ) {
        if let Some((dim, rest)) = dimensions.split_first() {
            atoms.sort_by(|a, b| a.marks.get(dim).cmp(&b.marks.get(dim)));
            for bucket in atoms.chunk_by_mut(|a, b| a.marks.get(dim) == b.marks.get(dim)) {
                if !bucket.iter().any(|a| a.matched) {
                    continue;
                }
                let mark = bucket[0].marks.get(dim).cloned();
                let mut next = filters.clone();
                next.insert(dim.clone(), mark.clone());
                let label = mark.clone().unwrap_or_else(|| format!("Unmarked ({dim})"));
                let id = group(
                    nodes,
                    Some(parent),
                    VirtualNodeKind::DimensionBucket {
                        dimension: dim.clone(),
                        mark,
                    },
                    label,
                    encode_lens_address(&next, dimensions),
                );
                self.partition(nodes, id, bucket, rest, &next);
            }
        } else {
            match self {
                Self::List => {
                    for a in atoms {
                        a.leaf(nodes, parent);
                    }
                }
                Self::Tree => families(nodes, parent, atoms),
                Self::Name | Self::Apps => {
                    let key = |a: &Atom<'_>, b: &Atom<'_>| a.key(self).cmp(b.key(self));
                    atoms.sort_by(key);
                    for members in atoms.chunk_by_mut(|a, b| key(a, b).is_eq()) {
                        if let [a] = members {
                            a.leaf(nodes, parent);
                            continue;
                        }
                        let name = members[0].key(self);
                        let prefix = if self == Self::Apps {
                            "app"
                        } else {
                            "proc-group"
                        };
                        let address = format!("{prefix}://{name}/{}", nodes[parent].address);
                        let id = group(
                            nodes,
                            Some(parent),
                            VirtualNodeKind::ProcessGroup { name: name.into() },
                            format!("{name} ×{}", members.len()),
                            address,
                        );
                        for a in members {
                            a.leaf(nodes, id);
                        }
                        total(nodes, id);
                    }
                }
            }
        }
        total(nodes, parent);
    }
}

struct Atom<'a> {
    p: &'a ProcessInfo,
    matched: bool,
    size: u64,
    marks: Marks,
}

impl Atom<'_> {
    fn address(&self, kind: &str) -> String {
        let pid = self.p.pid;
        match self.p.start_time {
            Some(start) => format!("{kind}://{pid}/{start}"),
            None => format!("{kind}://{pid}"),
        }
    }

    fn key(&self, grouping: ProcessGrouping) -> &str {
        if grouping == ProcessGrouping::Apps {
            self.p.app_name()
        } else {
            &self.p.name
        }
    }

    fn leaf(&mut self, nodes: &mut Vec<VirtualNode>, parent: usize) {
        let p = self.p;
        let id = nodes.len();
        nodes.push(VirtualNode {
            id,
            parent: Some(parent),
            children: Vec::new(),
            label: format!("{} ({})", p.name, p.pid),
            address: self.address("pid"),
            size: self.size,
            secondary_metric: p.cpu_pct as f64,
            item_count: 1,
            kind: VirtualNodeKind::Process { id: p.identity() },
            color_key: p.name.clone(),
            path_hint: p.exe.as_deref().or(p.cwd.as_deref()).map(str::to_owned),
            marks: std::mem::take(&mut self.marks),
        });
        nodes[parent].children.push(id);
    }
}

fn group(
    nodes: &mut Vec<VirtualNode>,
    parent: Option<usize>,
    kind: VirtualNodeKind,
    label: String,
    address: String,
) -> usize {
    let id = nodes.len();
    nodes.push(VirtualNode {
        id,
        parent,
        children: Vec::new(),
        color_key: match &kind {
            VirtualNodeKind::ProcessGroup { name } => name.clone(),
            _ => label.clone(),
        },
        label,
        address,
        size: 0,
        secondary_metric: 0.,
        item_count: 0,
        kind,
        path_hint: None,
        marks: Marks::new(),
    });
    if let Some(parent) = parent {
        nodes[parent].children.push(id);
    }
    id
}

fn total(nodes: &mut [VirtualNode], id: usize) {
    let mut children = std::mem::take(&mut nodes[id].children);
    children.sort_by_key(|&i| Reverse(nodes[i].size));
    nodes[id].size = children.iter().map(|&i| nodes[i].size).sum();
    nodes[id].item_count = children.iter().map(|&i| nodes[i].item_count).sum();
    nodes[id].secondary_metric = nodes[id].item_count as f64;
    nodes[id].children = children;
}

fn families(nodes: &mut Vec<VirtualNode>, parent: usize, atoms: &mut [Atom<'_>]) {
    let mut pids = HashMap::new();
    for (i, a) in atoms.iter().enumerate() {
        pids.entry(a.p.pid)
            .and_modify(|parent| *parent = None)
            .or_insert(Some(i));
    }
    let mut parents: Vec<_> = atoms
        .iter()
        .map(|a| a.p.ppid.and_then(|pid| pids.get(&pid).copied().flatten()))
        .collect();
    let mut seen = vec![None; atoms.len()];
    for (start, _) in atoms.iter().enumerate().filter(|(_, a)| a.matched) {
        let mut i = start;
        while seen[i].is_none() {
            seen[i] = Some(start);
            let Some(next) = parents[i] else { break };
            if seen[next] == Some(start) {
                parents[i] = None;
                break;
            }
            i = next;
        }
    }
    let mut children = vec![Vec::new(); atoms.len()];
    let mut pending = Vec::new();
    for (i, owner) in parents
        .into_iter()
        .enumerate()
        .filter(|(i, _)| seen[*i].is_some())
    {
        if let Some(owner) = owner {
            children[owner].push(i);
        } else {
            pending.push((i, parent));
        }
    }
    let first = nodes.len();
    while let Some((i, owner)) = pending.pop() {
        let a = &mut atoms[i];
        let branch = if children[i].is_empty() {
            owner
        } else {
            let name = format!("{} ({})", a.p.name, a.p.pid);
            let id = group(
                nodes,
                Some(owner),
                VirtualNodeKind::ProcessFamily { id: a.p.identity() },
                name,
                a.address("family"),
            );
            nodes[id].marks.clone_from(&a.marks);
            pending.extend(children[i].iter().map(|&child| (child, id)));
            id
        };
        a.leaf(nodes, branch);
    }
    for id in (first..nodes.len()).rev() {
        if !nodes[id].children.is_empty() {
            total(nodes, id);
        }
    }
}

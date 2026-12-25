use crate::classifier::{DiskAtom, LensClassifier, extract_disk_atoms};
use crate::types::{LensRoute, ProcessMetric};
use heft_core::resources::ProcessInfo;
use heft_core::snapshot::{
    ChangeMetric, ChangeResource, DiffEntry, DiffStatus, ProcessDiffEntry, SnapshotDiff,
};
use heft_core::tree::{
    DiskTree, NodeKind, VirtualNode, VirtualNodeId, VirtualNodeKind, VirtualTree,
};
use std::collections::{BTreeMap, HashMap};

pub fn encode_lens_address(marks: &BTreeMap<String, Option<String>>, arrange: &[String]) -> String {
    let arrange_part = arrange.join(",");
    let filter_part: Vec<String> = marks
        .iter()
        .map(|(k, v)| match v {
            Some(m) => format!("{k}={m}"),
            None => format!("{k}=_unmarked_"),
        })
        .collect();
    if filter_part.is_empty() {
        format!("lens://{arrange_part}")
    } else {
        format!("lens://{arrange_part}?{}", filter_part.join("&"))
    }
}

pub fn project_disk_tree(
    tree: &DiskTree,
    classifier: &LensClassifier,
    route: &LensRoute,
    max_location_depth: usize,
) -> VirtualTree {
    let atoms: Vec<DiskAtom> = extract_disk_atoms(tree, classifier)
        .into_iter()
        .filter(|atom| {
            route.filters.iter().all(|(dim, expected)| match expected {
                Some(m) => atom.marks.get(dim) == Some(m),
                None => !atom.marks.contains_key(dim),
            })
        })
        .collect();

    let total_bytes: u64 = atoms.iter().map(|a| a.bytes).sum();
    let total_count: u64 = atoms.iter().map(|a| a.count).sum();

    let mut nodes = vec![VirtualNode {
        id: 0,
        parent: None,
        children: Vec::new(),
        label: if route.arrange.is_empty() {
            tree.root_path.clone()
        } else {
            format!("Lens: {}", route.arrange.join(" → "))
        },
        address: encode_lens_address(&route.filters, &route.arrange),
        size: total_bytes,
        secondary_metric: total_count as f64,
        item_count: total_count,
        kind: VirtualNodeKind::Root,
        color_key: "root".to_string(),
        path_hint: Some(tree.root_path.clone()),
        marks: BTreeMap::new(),
        has_more_children: false,
    }];

    let atom_refs: Vec<&DiskAtom> = atoms.iter().collect();
    partition_disk_level(
        &mut nodes,
        0,
        &atom_refs,
        &route.arrange,
        0,
        &route.filters,
        max_location_depth.clamp(1, 12),
    );

    VirtualTree {
        root: 0,
        nodes,
        unit_label: "Bytes".to_string(),
        is_byte_unit: true,
    }
}

fn partition_disk_level(
    nodes: &mut Vec<VirtualNode>,
    parent_vid: VirtualNodeId,
    atoms: &[&DiskAtom],
    arrange: &[String],
    level: usize,
    accumulated_marks: &BTreeMap<String, Option<String>>,
    max_location_depth: usize,
) {
    if atoms.is_empty() {
        return;
    }

    if level >= arrange.len() {
        build_location_subtree(nodes, parent_vid, atoms, max_location_depth);
        return;
    }

    let dim = &arrange[level];
    let mut buckets: BTreeMap<Option<String>, Vec<&DiskAtom>> = BTreeMap::new();
    for &atom in atoms {
        let mark = atom.marks.get(dim).cloned();
        buckets.entry(mark).or_default().push(atom);
    }

    let mut entries: Vec<(Option<String>, Vec<&DiskAtom>, u64, u64)> = buckets
        .into_iter()
        .map(|(mark, list)| {
            let bytes: u64 = list.iter().map(|a| a.bytes).sum();
            let count: u64 = list.iter().map(|a| a.count).sum();
            (mark, list, bytes, count)
        })
        .collect();
    entries.sort_by_key(|item| std::cmp::Reverse(item.2));

    for (mark, list, bytes, count) in entries {
        let mut next_marks = accumulated_marks.clone();
        next_marks.insert(dim.clone(), mark.clone());

        let label = match &mark {
            Some(m) => m.clone(),
            None => format!("Unmarked ({dim})"),
        };
        let mut resolved_map = BTreeMap::new();
        for (k, v) in &next_marks {
            if let Some(val) = v {
                resolved_map.insert(k.clone(), val.clone());
            }
        }

        let vid = nodes.len();
        nodes.push(VirtualNode {
            id: vid,
            parent: Some(parent_vid),
            children: Vec::new(),
            label: label.clone(),
            address: encode_lens_address(&next_marks, arrange),
            size: bytes,
            secondary_metric: count as f64,
            item_count: count,
            kind: VirtualNodeKind::DimensionBucket {
                dimension: dim.clone(),
                mark: mark.clone(),
            },
            color_key: format!("{dim}:{label}"),
            path_hint: None,
            marks: resolved_map,
            has_more_children: false,
        });
        nodes[parent_vid].children.push(vid);

        partition_disk_level(
            nodes,
            vid,
            &list,
            arrange,
            level + 1,
            &next_marks,
            max_location_depth,
        );
    }
}

const VISIBLE_SHARE: u64 = 100_000;

fn build_location_subtree(
    nodes: &mut Vec<VirtualNode>,
    parent_vid: VirtualNodeId,
    atoms: &[&DiskAtom],
    max_depth: usize,
) {
    let folder = common_path_prefix(atoms);
    let mut sorted = atoms.to_vec();
    sorted.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let smallest_visible = nodes[0].size / VISIBLE_SHARE;
    place_folder(
        nodes,
        parent_vid,
        &sorted,
        folder.trim_end_matches('/'),
        max_depth,
        smallest_visible,
    );
}

fn place_folder(
    nodes: &mut Vec<VirtualNode>,
    parent_vid: VirtualNodeId,
    sorted: &[&DiskAtom],
    folder: &str,
    levels_left: usize,
    smallest_visible: u64,
) {
    if levels_left == 0 {
        return;
    }
    let name_of = |atom: &DiskAtom| -> usize {
        atom.path[folder.len()..]
            .trim_start_matches('/')
            .split('/')
            .next()
            .map_or(0, str::len)
    };
    let mut folded = (0u64, 0u64);
    let mut rest = sorted;
    while let Some(first) = rest.first() {
        let name_len = name_of(first);
        if name_len == 0 {
            rest = &rest[1..];
            continue;
        }
        let path = &first.path[..folder.len() + 1 + name_len];
        let len = rest
            .iter()
            .take_while(|atom| {
                atom.path
                    .strip_prefix(path)
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
            })
            .count();
        let (group, next) = rest.split_at(len);
        rest = next;
        let size: u64 = group.iter().map(|atom| atom.bytes).sum();
        let count: u64 = group.iter().map(|atom| atom.count).sum();
        if size < smallest_visible {
            folded = (folded.0 + size, folded.1 + count);
            continue;
        }
        let kind = if first.path == path {
            VirtualNodeKind::File { path: path.into() }
        } else {
            VirtualNodeKind::Directory { path: path.into() }
        };
        let vid = push_location(nodes, parent_vid, path, kind, (size, count), &first.marks);
        place_folder(nodes, vid, group, path, levels_left - 1, smallest_visible);
    }
    let mut children = std::mem::take(&mut nodes[parent_vid].children);
    children.sort_by_key(|&id| std::cmp::Reverse(nodes[id].size));
    nodes[parent_vid].children = children;
    if folded.0 > 0 {
        let path = format!("{folder}/({} smaller items)", folded.1);
        push_location(
            nodes,
            parent_vid,
            &path,
            VirtualNodeKind::OtherFiles,
            folded,
            &BTreeMap::new(),
        );
    }
}

fn push_location(
    nodes: &mut Vec<VirtualNode>,
    parent: VirtualNodeId,
    path: &str,
    kind: VirtualNodeKind,
    (size, item_count): (u64, u64),
    marks: &BTreeMap<String, String>,
) -> VirtualNodeId {
    let id = nodes.len();
    let label = path.rsplit('/').next().unwrap_or(path).to_string();
    nodes.push(VirtualNode {
        id,
        parent: Some(parent),
        children: Vec::new(),
        address: path.to_string(),
        size,
        secondary_metric: item_count as f64,
        item_count,
        path_hint: (kind != VirtualNodeKind::OtherFiles).then(|| path.to_string()),
        kind,
        color_key: label.clone(),
        label,
        marks: marks.clone(),
        has_more_children: false,
    });
    nodes[parent].children.push(id);
    id
}

fn common_path_prefix(atoms: &[&DiskAtom]) -> String {
    common_path_prefix_iter(atoms.iter().map(|a| a.path.as_str()))
}

fn common_path_prefix_iter<'a>(mut paths: impl Iterator<Item = &'a str>) -> String {
    let Some(first) = paths.next() else {
        return "/".to_string();
    };
    let mut prefix_parts: Vec<&str> = first.split('/').collect();
    if prefix_parts.len() > 1 {
        prefix_parts.pop();
    }
    for path in paths {
        let parts: Vec<&str> = path.split('/').collect();
        let mut match_len = 0usize;
        while match_len < prefix_parts.len()
            && match_len < parts.len()
            && prefix_parts[match_len] == parts[match_len]
        {
            match_len += 1;
        }
        prefix_parts.truncate(match_len);
    }
    let joined = prefix_parts.join("/");
    if joined.is_empty() {
        "/".to_string()
    } else {
        joined
    }
}

struct DiffAtom<'a> {
    entry: &'a DiffEntry,
    metric_bytes: u64,
    marks: BTreeMap<String, String>,
}

pub fn project_diff_tree(
    diff: &SnapshotDiff,
    classifier: &LensClassifier,
    route: &LensRoute,
    metric: ChangeMetric,
    max_location_depth: usize,
) -> VirtualTree {
    let atoms: Vec<DiffAtom<'_>> = diff
        .entries
        .iter()
        .filter_map(|entry| {
            let metric_bytes = metric.select_value(entry.delta_bytes);
            if metric_bytes == 0 {
                return None;
            }
            let marks = classifier.classify_path(&entry.path);
            let matches_filters = route.filters.iter().all(|(dim, expected)| match expected {
                Some(m) => marks.get(dim) == Some(m),
                None => !marks.contains_key(dim),
            });
            matches_filters.then_some(DiffAtom {
                entry,
                metric_bytes,
                marks,
            })
        })
        .collect();

    let mut nodes = vec![VirtualNode {
        id: 0,
        parent: None,
        children: Vec::new(),
        label: if route.arrange.is_empty() {
            format!("{} ({})", diff.root_path, metric.label())
        } else {
            format!(
                "Lens: {} ({})",
                route.arrange.join(" → "),
                metric.unit_label()
            )
        },
        address: encode_lens_address(&route.filters, &route.arrange),
        size: 0,
        secondary_metric: 0.0,
        item_count: 0,
        kind: VirtualNodeKind::Root,
        color_key: "root".to_string(),
        path_hint: Some(diff.root_path.clone()),
        marks: BTreeMap::new(),
        has_more_children: false,
    }];

    let refs: Vec<&DiffAtom<'_>> = atoms.iter().collect();
    apply_diff_marks(&mut nodes[0], &refs, BTreeMap::new(), None);
    partition_diff_level(
        &mut nodes,
        0,
        &refs,
        &route.arrange,
        0,
        &route.filters,
        max_location_depth.clamp(1, 12),
    );

    VirtualTree {
        root: 0,
        nodes,
        unit_label: metric.unit_label().to_string(),
        is_byte_unit: true,
    }
}

fn apply_diff_marks(
    node: &mut VirtualNode,
    atoms: &[&DiffAtom<'_>],
    mut marks: BTreeMap<String, String>,
    status_hint: Option<DiffStatus>,
) {
    let mut before_sum = 0u64;
    let mut after_sum = 0u64;
    let mut signed_delta = 0i64;
    let mut metric_sum = 0u64;
    let mut file_sum = 0u64;

    for a in atoms {
        before_sum = before_sum.saturating_add(a.entry.before_bytes);
        after_sum = after_sum.saturating_add(a.entry.after_bytes);
        signed_delta = signed_delta.saturating_add(a.entry.delta_bytes);
        metric_sum = metric_sum.saturating_add(a.metric_bytes);
        file_sum = file_sum.saturating_add(a.entry.delta_files.unsigned_abs().max(1));
    }

    let status = status_hint.unwrap_or({
        if before_sum == 0 && after_sum > 0 {
            DiffStatus::Added
        } else if after_sum == 0 && before_sum > 0 {
            DiffStatus::Removed
        } else if signed_delta > 0 {
            DiffStatus::Grew
        } else if signed_delta < 0 {
            DiffStatus::Shrank
        } else {
            DiffStatus::Unchanged
        }
    });

    marks.insert("before".to_string(), before_sum.to_string());
    marks.insert("after".to_string(), after_sum.to_string());
    marks.insert("delta".to_string(), signed_delta.to_string());
    marks.insert("status".to_string(), status.label().to_string());

    node.size = metric_sum;
    node.secondary_metric = signed_delta as f64;
    node.item_count = file_sum;
    node.marks = marks;
}

fn partition_diff_level(
    nodes: &mut Vec<VirtualNode>,
    parent_vid: VirtualNodeId,
    atoms: &[&DiffAtom<'_>],
    arrange: &[String],
    level: usize,
    accumulated_marks: &BTreeMap<String, Option<String>>,
    max_location_depth: usize,
) {
    if atoms.is_empty() {
        return;
    }
    if level >= arrange.len() {
        build_diff_location_subtree(nodes, parent_vid, atoms, max_location_depth);
        return;
    }

    let dim = &arrange[level];
    let mut buckets: BTreeMap<Option<String>, Vec<&DiffAtom<'_>>> = BTreeMap::new();
    for &atom in atoms {
        let mark = atom.marks.get(dim).cloned();
        buckets.entry(mark).or_default().push(atom);
    }

    let mut entries: Vec<(Option<String>, Vec<&DiffAtom<'_>>, u64)> = buckets
        .into_iter()
        .map(|(mark, list)| {
            let metric_sum = list.iter().map(|a| a.metric_bytes).sum();
            (mark, list, metric_sum)
        })
        .collect();
    entries.sort_by_key(|item| std::cmp::Reverse(item.2));

    for (mark, list, _) in entries {
        let mut next_marks = accumulated_marks.clone();
        next_marks.insert(dim.clone(), mark.clone());

        let label = match &mark {
            Some(m) => m.clone(),
            None => format!("Unmarked ({dim})"),
        };
        let mut resolved_map = BTreeMap::new();
        for (k, v) in &next_marks {
            if let Some(val) = v {
                resolved_map.insert(k.clone(), val.clone());
            }
        }

        let vid = nodes.len();
        let mut bucket_node = VirtualNode {
            id: vid,
            parent: Some(parent_vid),
            children: Vec::new(),
            label: label.clone(),
            address: encode_lens_address(&next_marks, arrange),
            size: 0,
            secondary_metric: 0.0,
            item_count: 0,
            kind: VirtualNodeKind::DimensionBucket {
                dimension: dim.clone(),
                mark: mark.clone(),
            },
            color_key: format!("{dim}:{label}"),
            path_hint: None,
            marks: BTreeMap::new(),
            has_more_children: false,
        };
        apply_diff_marks(&mut bucket_node, &list, resolved_map, None);
        nodes.push(bucket_node);
        nodes[parent_vid].children.push(vid);

        partition_diff_level(
            nodes,
            vid,
            &list,
            arrange,
            level + 1,
            &next_marks,
            max_location_depth,
        );
    }
}

fn build_diff_location_subtree(
    nodes: &mut Vec<VirtualNode>,
    parent_vid: VirtualNodeId,
    atoms: &[&DiffAtom<'_>],
    max_depth: usize,
) {
    let prefix = common_path_prefix_iter(atoms.iter().map(|a| a.entry.path.as_str()));
    let mut path_to_vid: HashMap<String, VirtualNodeId> = HashMap::new();
    path_to_vid.insert(prefix.clone(), parent_vid);

    let mut per_vid_atoms: HashMap<VirtualNodeId, Vec<&DiffAtom<'_>>> = HashMap::new();

    for &atom in atoms {
        let rel = if prefix == "/" {
            atom.entry.path.trim_start_matches('/')
        } else if atom.entry.path == prefix {
            ""
        } else {
            atom.entry
                .path
                .strip_prefix(&prefix)
                .unwrap_or(&atom.entry.path)
                .trim_start_matches('/')
        };

        let segments: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
        if segments.is_empty() {
            continue;
        }

        let depth_cap = segments.len().min(max_depth);
        let mut cur_parent_vid = parent_vid;
        let mut cur_path = prefix.clone();

        for (idx, seg) in segments.iter().take(depth_cap).enumerate() {
            let is_leaf = idx + 1 == depth_cap;
            if cur_path == "/" {
                cur_path = format!("/{seg}");
            } else {
                cur_path = format!("{cur_path}/{seg}");
            }

            let vid = if let Some(&existing_vid) = path_to_vid.get(&cur_path) {
                existing_vid
            } else {
                let vid = nodes.len();
                let kind = if is_leaf
                    && segments.len() == depth_cap
                    && matches!(atom.entry.kind, NodeKind::File)
                {
                    VirtualNodeKind::File {
                        path: cur_path.clone(),
                    }
                } else {
                    VirtualNodeKind::Directory {
                        path: cur_path.clone(),
                    }
                };
                nodes.push(VirtualNode {
                    id: vid,
                    parent: Some(cur_parent_vid),
                    children: Vec::new(),
                    label: (*seg).to_string(),
                    address: cur_path.clone(),
                    size: 0,
                    secondary_metric: 0.0,
                    item_count: 0,
                    kind,
                    color_key: cur_path.clone(),
                    path_hint: Some(cur_path.clone()),
                    marks: atom.marks.clone(),
                    has_more_children: false,
                });
                nodes[cur_parent_vid].children.push(vid);
                path_to_vid.insert(cur_path.clone(), vid);
                vid
            };

            per_vid_atoms.entry(vid).or_default().push(atom);
            cur_parent_vid = vid;
        }
    }

    for (vid, list) in per_vid_atoms {
        let base_marks = nodes[vid].marks.clone();
        let status_hint = if list.len() == 1 {
            Some(list[0].entry.status)
        } else {
            None
        };
        apply_diff_marks(&mut nodes[vid], &list, base_marks, status_hint);
    }

    let mut stack = vec![parent_vid];
    while let Some(vid) = stack.pop() {
        let mut children = std::mem::take(&mut nodes[vid].children);
        children.sort_by(|&a, &b| nodes[b].size.cmp(&nodes[a].size));
        for &c in &children {
            stack.push(c);
        }
        nodes[vid].children = children;
    }
}

pub fn project_processes(
    processes: &[ProcessInfo],
    classifier: &LensClassifier,
    route: &LensRoute,
    metric: ProcessMetric,
) -> VirtualTree {
    struct ProcAtom<'a> {
        proc: &'a ProcessInfo,
        value: u64,
        marks: BTreeMap<String, String>,
    }

    let atoms: Vec<ProcAtom<'_>> = processes
        .iter()
        .filter_map(|p| {
            let value = match metric {
                ProcessMetric::Cpu => (p.cpu_pct.max(0.0) * 100.0).round() as u64,
                ProcessMetric::Memory => p.effective_memory_bytes(),
            };
            if value == 0 {
                return None;
            }
            let marks = classifier.classify_process(p);
            let matches = route.filters.iter().all(|(dim, expected)| match expected {
                Some(m) => marks.get(dim) == Some(m),
                None => !marks.contains_key(dim),
            });
            if matches {
                Some(ProcAtom {
                    proc: p,
                    value,
                    marks,
                })
            } else {
                None
            }
        })
        .collect();

    let total: u64 = atoms.iter().map(|a| a.value).sum();
    let count = atoms.len() as u64;

    let mut nodes = vec![VirtualNode {
        id: 0,
        parent: None,
        children: Vec::new(),
        label: if route.arrange.is_empty() {
            "All Processes".to_string()
        } else {
            format!("Processes: {}", route.arrange.join(" → "))
        },
        address: encode_lens_address(&route.filters, &route.arrange),
        size: total,
        secondary_metric: count as f64,
        item_count: count,
        kind: VirtualNodeKind::Root,
        color_key: "processes".to_string(),
        path_hint: None,
        marks: BTreeMap::new(),
        has_more_children: false,
    }];

    fn partition_procs(
        nodes: &mut Vec<VirtualNode>,
        parent_vid: VirtualNodeId,
        atoms: &[&ProcAtom<'_>],
        arrange: &[String],
        level: usize,
        accumulated: &BTreeMap<String, Option<String>>,
    ) {
        if atoms.is_empty() {
            return;
        }
        if level >= arrange.len() {
            let mut by_name: BTreeMap<&str, Vec<&ProcAtom<'_>>> = BTreeMap::new();
            for &a in atoms {
                by_name.entry(a.proc.name.as_str()).or_default().push(a);
            }
            let mut groups: Vec<(&str, Vec<&ProcAtom<'_>>, u64)> = by_name
                .into_iter()
                .map(|(name, list)| {
                    let s = list.iter().map(|a| a.value).sum();
                    (name, list, s)
                })
                .collect();
            groups.sort_by_key(|item| std::cmp::Reverse(item.2));

            for (name, list, sum) in groups {
                if list.len() == 1 {
                    let a = list[0];
                    let vid = nodes.len();
                    nodes.push(VirtualNode {
                        id: vid,
                        parent: Some(parent_vid),
                        children: Vec::new(),
                        label: format!("{} ({})", a.proc.name, a.proc.pid),
                        address: format!("pid://{}", a.proc.pid),
                        size: a.value,
                        secondary_metric: a.proc.cpu_pct as f64,
                        item_count: 1,
                        kind: VirtualNodeKind::Process { pid: a.proc.pid },
                        color_key: a.proc.name.clone(),
                        path_hint: a.proc.exe.clone().or_else(|| a.proc.cwd.clone()),
                        marks: a.marks.clone(),
                        has_more_children: false,
                    });
                    nodes[parent_vid].children.push(vid);
                } else {
                    let group_vid = nodes.len();
                    nodes.push(VirtualNode {
                        id: group_vid,
                        parent: Some(parent_vid),
                        children: Vec::new(),
                        label: format!("{name} ×{}", list.len()),
                        address: format!("proc-group://{name}"),
                        size: sum,
                        secondary_metric: list.iter().map(|a| a.proc.cpu_pct as f64).sum(),
                        item_count: list.len() as u64,
                        kind: VirtualNodeKind::ProcessGroup {
                            name: name.to_string(),
                        },
                        color_key: name.to_string(),
                        path_hint: list[0].proc.exe.clone(),
                        marks: list[0].marks.clone(),
                        has_more_children: false,
                    });
                    nodes[parent_vid].children.push(group_vid);

                    let mut sorted = list;
                    sorted.sort_by_key(|item| std::cmp::Reverse(item.value));
                    for a in sorted {
                        let pid_vid = nodes.len();
                        nodes.push(VirtualNode {
                            id: pid_vid,
                            parent: Some(group_vid),
                            children: Vec::new(),
                            label: format!("PID {}", a.proc.pid),
                            address: format!("pid://{}", a.proc.pid),
                            size: a.value,
                            secondary_metric: a.proc.cpu_pct as f64,
                            item_count: 1,
                            kind: VirtualNodeKind::Process { pid: a.proc.pid },
                            color_key: name.to_string(),
                            path_hint: a.proc.exe.clone().or_else(|| a.proc.cwd.clone()),
                            marks: a.marks.clone(),
                            has_more_children: false,
                        });
                        nodes[group_vid].children.push(pid_vid);
                    }
                }
            }
            return;
        }

        let dim = &arrange[level];
        let mut buckets: BTreeMap<Option<String>, Vec<&ProcAtom<'_>>> = BTreeMap::new();
        for &a in atoms {
            let m = a.marks.get(dim).cloned();
            buckets.entry(m).or_default().push(a);
        }
        let mut entries: Vec<(Option<String>, Vec<&ProcAtom<'_>>, u64)> = buckets
            .into_iter()
            .map(|(m, list)| {
                let s = list.iter().map(|a| a.value).sum();
                (m, list, s)
            })
            .collect();
        entries.sort_by_key(|item| std::cmp::Reverse(item.2));

        for (mark, list, sum) in entries {
            let mut next_marks = accumulated.clone();
            next_marks.insert(dim.clone(), mark.clone());
            let label = match &mark {
                Some(m) => m.clone(),
                None => format!("Unmarked ({dim})"),
            };
            let vid = nodes.len();
            nodes.push(VirtualNode {
                id: vid,
                parent: Some(parent_vid),
                children: Vec::new(),
                label: label.clone(),
                address: encode_lens_address(&next_marks, arrange),
                size: sum,
                secondary_metric: list.len() as f64,
                item_count: list.len() as u64,
                kind: VirtualNodeKind::DimensionBucket {
                    dimension: dim.clone(),
                    mark: mark.clone(),
                },
                color_key: format!("{dim}:{label}"),
                path_hint: None,
                marks: BTreeMap::new(),
                has_more_children: false,
            });
            nodes[parent_vid].children.push(vid);
            partition_procs(nodes, vid, &list, arrange, level + 1, &next_marks);
        }
    }

    let refs: Vec<&ProcAtom<'_>> = atoms.iter().collect();
    partition_procs(&mut nodes, 0, &refs, &route.arrange, 0, &route.filters);

    VirtualTree {
        root: 0,
        nodes,
        unit_label: match metric {
            ProcessMetric::Cpu => "CPU %".to_string(),
            ProcessMetric::Memory => "Memory".to_string(),
        },
        is_byte_unit: matches!(metric, ProcessMetric::Memory),
    }
}

pub fn project_process_diff_tree(
    diff: &SnapshotDiff,
    classifier: &LensClassifier,
    route: &LensRoute,
    proc_metric: ProcessMetric,
    change_metric: ChangeMetric,
) -> VirtualTree {
    struct ProcDiffAtom<'a> {
        entry: &'a ProcessDiffEntry,
        metric_val: u64,
        before_raw: i64,
        after_raw: i64,
        delta_raw: i64,
        status: DiffStatus,
        marks: BTreeMap<String, String>,
    }

    let is_mem = matches!(proc_metric, ProcessMetric::Memory);
    let atoms: Vec<ProcDiffAtom<'_>> = diff
        .process_diffs
        .iter()
        .filter_map(|p| {
            let (metric_val, before_raw, after_raw, delta_raw, status) = if is_mem {
                let d = p.delta_mem_bytes;
                let v = change_metric.select_value(d);
                let st = if p.before_count == 0 {
                    DiffStatus::Added
                } else if p.after_count == 0 {
                    DiffStatus::Removed
                } else if d > 0 {
                    DiffStatus::Grew
                } else {
                    DiffStatus::Shrank
                };
                (
                    v,
                    p.before_mem_bytes as i64,
                    p.after_mem_bytes as i64,
                    d,
                    st,
                )
            } else {
                let dc = p.delta_cpu_pct as f64;
                let v = (change_metric.select_f64(dc) * 100.0).round() as u64;
                let b_s = (p.before_cpu_pct as f64 * 100.0).round() as i64;
                let a_s = (p.after_cpu_pct as f64 * 100.0).round() as i64;
                let d_s = (dc * 100.0).round() as i64;
                let st = if p.before_count == 0 {
                    DiffStatus::Added
                } else if p.after_count == 0 {
                    DiffStatus::Removed
                } else if dc > 0.0 {
                    DiffStatus::Grew
                } else {
                    DiffStatus::Shrank
                };
                (v, b_s, a_s, d_s, st)
            };
            if metric_val == 0 {
                return None;
            }
            let synth = ProcessInfo {
                start_time: None,
                pid: 0,
                ppid: None,
                name: p.key.clone(),
                exe: p.exe.clone(),
                cwd: p.cwd.clone(),
                cpu_pct: p.after_cpu_pct,
                rss_bytes: p.after_mem_bytes,
                footprint_bytes: None,
                status: String::new(),
                user: None,
            };
            let marks = classifier.classify_process(&synth);
            let ok = route.filters.iter().all(|(dim, expected)| match expected {
                Some(m) => marks.get(dim) == Some(m),
                None => !marks.contains_key(dim),
            });
            ok.then_some(ProcDiffAtom {
                entry: p,
                metric_val,
                before_raw,
                after_raw,
                delta_raw,
                status,
                marks,
            })
        })
        .collect();

    let mut nodes = vec![VirtualNode {
        id: 0,
        parent: None,
        children: Vec::new(),
        label: if route.arrange.is_empty() {
            format!(
                "Processes ({})",
                ChangeResource::from_proc_metric(proc_metric).label()
            )
        } else {
            format!(
                "Lens: {} ({})",
                route.arrange.join(" → "),
                change_metric.unit_label()
            )
        },
        address: encode_lens_address(&route.filters, &route.arrange),
        size: 0,
        secondary_metric: 0.0,
        item_count: 0,
        kind: VirtualNodeKind::Root,
        color_key: "proc_diff_root".to_string(),
        path_hint: None,
        marks: BTreeMap::new(),
        has_more_children: false,
    }];

    fn stamp_proc_node(
        node: &mut VirtualNode,
        list: &[&ProcDiffAtom<'_>],
        mut marks: BTreeMap<String, String>,
        is_mem: bool,
        status_hint: Option<DiffStatus>,
    ) {
        let mut b = 0i64;
        let mut a = 0i64;
        let mut d = 0i64;
        let mut m = 0u64;
        for item in list {
            b = b.saturating_add(item.before_raw);
            a = a.saturating_add(item.after_raw);
            d = d.saturating_add(item.delta_raw);
            m = m.saturating_add(item.metric_val);
        }
        let st = status_hint.unwrap_or({
            if b == 0 && a > 0 {
                DiffStatus::Added
            } else if a == 0 && b > 0 {
                DiffStatus::Removed
            } else if d > 0 {
                DiffStatus::Grew
            } else if d < 0 {
                DiffStatus::Shrank
            } else {
                DiffStatus::Unchanged
            }
        });
        marks.insert("before".to_string(), b.max(0).to_string());
        marks.insert("after".to_string(), a.max(0).to_string());
        marks.insert("delta".to_string(), d.to_string());
        marks.insert("status".to_string(), st.label().to_string());
        if !is_mem {
            marks.insert("unit".to_string(), "milli_pct".to_string());
        }
        node.size = m;
        node.secondary_metric = d as f64;
        node.item_count = list.len() as u64;
        node.marks = marks;
    }

    fn partition(
        nodes: &mut Vec<VirtualNode>,
        parent_vid: VirtualNodeId,
        atoms: &[&ProcDiffAtom<'_>],
        arrange: &[String],
        level: usize,
        accumulated: &BTreeMap<String, Option<String>>,
        is_mem: bool,
    ) {
        if atoms.is_empty() {
            return;
        }
        if level >= arrange.len() {
            let mut sorted = atoms.to_vec();
            sorted.sort_by_key(|item| std::cmp::Reverse(item.metric_val));
            for atom in sorted {
                let vid = nodes.len();
                let mut node = VirtualNode {
                    id: vid,
                    parent: Some(parent_vid),
                    children: Vec::new(),
                    label: atom.entry.key.clone(),
                    address: format!("proc://{}", atom.entry.key),
                    size: 0,
                    secondary_metric: 0.0,
                    item_count: 1,
                    kind: VirtualNodeKind::ProcessGroup {
                        name: atom.entry.key.clone(),
                    },
                    color_key: atom.entry.key.clone(),
                    path_hint: atom.entry.exe.clone().or_else(|| atom.entry.cwd.clone()),
                    marks: BTreeMap::new(),
                    has_more_children: false,
                };
                stamp_proc_node(
                    &mut node,
                    &[atom],
                    atom.marks.clone(),
                    is_mem,
                    Some(atom.status),
                );
                nodes.push(node);
                nodes[parent_vid].children.push(vid);
            }
            return;
        }

        let dim = &arrange[level];
        let mut buckets: BTreeMap<Option<String>, Vec<&ProcDiffAtom<'_>>> = BTreeMap::new();
        for &a in atoms {
            buckets
                .entry(a.marks.get(dim).cloned())
                .or_default()
                .push(a);
        }
        let mut entries: Vec<(Option<String>, Vec<&ProcDiffAtom<'_>>, u64)> = buckets
            .into_iter()
            .map(|(m, list)| {
                let sum = list.iter().map(|a| a.metric_val).sum();
                (m, list, sum)
            })
            .collect();
        entries.sort_by_key(|item| std::cmp::Reverse(item.2));

        for (mark, list, _) in entries {
            let mut next_marks = accumulated.clone();
            next_marks.insert(dim.clone(), mark.clone());
            let label = match &mark {
                Some(m) => m.clone(),
                None => format!("Unmarked ({dim})"),
            };
            let mut resolved = BTreeMap::new();
            for (k, v) in &next_marks {
                if let Some(val) = v {
                    resolved.insert(k.clone(), val.clone());
                }
            }
            let vid = nodes.len();
            let mut bucket = VirtualNode {
                id: vid,
                parent: Some(parent_vid),
                children: Vec::new(),
                label: label.clone(),
                address: encode_lens_address(&next_marks, arrange),
                size: 0,
                secondary_metric: 0.0,
                item_count: 0,
                kind: VirtualNodeKind::DimensionBucket {
                    dimension: dim.clone(),
                    mark: mark.clone(),
                },
                color_key: format!("{dim}:{label}"),
                path_hint: None,
                marks: BTreeMap::new(),
                has_more_children: false,
            };
            stamp_proc_node(&mut bucket, &list, resolved, is_mem, None);
            nodes.push(bucket);
            nodes[parent_vid].children.push(vid);
            partition(nodes, vid, &list, arrange, level + 1, &next_marks, is_mem);
        }
    }

    let refs: Vec<&ProcDiffAtom<'_>> = atoms.iter().collect();
    stamp_proc_node(&mut nodes[0], &refs, BTreeMap::new(), is_mem, None);
    partition(
        &mut nodes,
        0,
        &refs,
        &route.arrange,
        0,
        &route.filters,
        is_mem,
    );

    VirtualTree {
        root: 0,
        nodes,
        unit_label: if is_mem {
            format!("RAM {}", change_metric.unit_label())
        } else {
            format!("CPU% {}", change_metric.unit_label())
        },
        is_byte_unit: is_mem,
    }
}

trait ProcMetricExt {
    fn from_proc_metric(m: ProcessMetric) -> Self;
}

impl ProcMetricExt for ChangeResource {
    fn from_proc_metric(m: ProcessMetric) -> Self {
        match m {
            ProcessMetric::Cpu => ChangeResource::Cpu,
            ProcessMetric::Memory => ChangeResource::Memory,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::starter::starter_config;
    use crate::types::ResourceKind;
    use heft_core::tree::{DiskTree, NodeKind};

    #[test]
    fn test_project_disk_tree_multi_level_route() {
        let cfg = starter_config("/Users/example");
        let clf = LensClassifier::compile(&cfg, ResourceKind::Disk).unwrap();

        let mut tree = DiskTree::new("/Users/example/repos");
        let heft = tree.add_child(
            0,
            "heft".into(),
            NodeKind::Dir,
            heft_core::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        let target = tree.add_child(
            heft,
            "target".into(),
            NodeKind::Dir,
            heft_core::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        let src = tree.add_child(
            heft,
            "src".into(),
            NodeKind::Dir,
            heft_core::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        tree.add_child(
            target,
            "app".into(),
            NodeKind::File,
            heft_core::tree::EntryStats {
                logical_size: 1000,
                allocated_size: 10_000,
                file_count: 1,
                mtime: 0,
            },
        );
        tree.add_child(
            src,
            "lib.rs".into(),
            NodeKind::File,
            heft_core::tree::EntryStats {
                logical_size: 500,
                allocated_size: 2_000,
                file_count: 1,
                mtime: 0,
            },
        );
        tree.finalize_sizes();

        let route = LensRoute {
            arrange: vec!["Care".into(), "Project".into()],
            filters: BTreeMap::new(),
        };
        let vtree = project_disk_tree(&tree, &clf, &route, 6);
        assert_eq!(vtree.nodes[0].size, 12_000);
        assert_eq!(vtree.nodes[0].children.len(), 2);
        let first_bucket = &vtree.nodes[vtree.nodes[0].children[0]];
        assert_eq!(first_bucket.label, "Regenerable");
        assert_eq!(first_bucket.size, 10_000);
    }

    #[test]
    fn huge_folders_fold_into_one_row_without_losing_bytes() {
        let stats = |bytes| heft_core::tree::EntryStats {
            logical_size: bytes,
            allocated_size: bytes,
            file_count: 1,
            mtime: 0,
        };
        let mut tree = DiskTree::new("/Users/example/repos");
        let app = tree.add_child(0, "app".into(), NodeKind::Dir, stats(0));
        let sibling = tree.add_child(0, "app-old".into(), NodeKind::Dir, stats(0));
        tree.add_child(app, "big".into(), NodeKind::File, stats(1_000_000_000));
        tree.add_child(sibling, "kept".into(), NodeKind::File, stats(500_000_000));
        for index in 0..5_000 {
            tree.add_child(app, format!("tiny-{index}"), NodeKind::File, stats(1_000));
        }
        tree.finalize_sizes();
        let cfg = starter_config("/Users/example");
        let clf = LensClassifier::compile(&cfg, ResourceKind::Disk).unwrap();
        let view = project_disk_tree(&tree, &clf, &LensRoute::default(), 12);
        assert_eq!(view.nodes[view.root].size, 1_505_000_000);
        assert_eq!(view.nodes.len(), 6);
        for node in view.nodes.iter().filter(|n| !n.children.is_empty()) {
            let children: u64 = node.children.iter().map(|&id| view.nodes[id].size).sum();
            assert_eq!(children, node.size, "{}", node.label);
        }
        let folded = view
            .nodes
            .iter()
            .find(|n| n.kind == VirtualNodeKind::OtherFiles)
            .unwrap();
        assert_eq!((folded.size, folded.item_count), (5_000_000, 5_000));
        let labels: Vec<&str> = view.nodes[0]
            .children
            .iter()
            .map(|&id| view.nodes[id].label.as_str())
            .collect();
        assert_eq!(labels, ["app", "app-old"]);
    }

    #[test]
    fn test_project_diff_through_multi_lens() {
        use heft_core::snapshot::{HostSnapshot, SnapshotScope, diff_snapshots};

        let cfg = starter_config("/Users/example");
        let clf = LensClassifier::compile(&cfg, ResourceKind::Disk).unwrap();

        let mut before = DiskTree::new("/Users/example/repos");
        let b_heft = before.add_child(
            0,
            "heft".into(),
            NodeKind::Dir,
            heft_core::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        let b_target = before.add_child(
            b_heft,
            "target".into(),
            NodeKind::Dir,
            heft_core::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        before.add_child(
            b_target,
            "app".into(),
            NodeKind::File,
            heft_core::tree::EntryStats {
                logical_size: 1000,
                allocated_size: 10_000,
                file_count: 1,
                mtime: 0,
            },
        );
        before.finalize_sizes();

        let mut after = DiskTree::new("/Users/example/repos");
        let a_heft = after.add_child(
            0,
            "heft".into(),
            NodeKind::Dir,
            heft_core::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        let a_target = after.add_child(
            a_heft,
            "target".into(),
            NodeKind::Dir,
            heft_core::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        let a_src = after.add_child(
            a_heft,
            "src".into(),
            NodeKind::Dir,
            heft_core::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        after.add_child(
            a_target,
            "app".into(),
            NodeKind::File,
            heft_core::tree::EntryStats {
                logical_size: 1000,
                allocated_size: 25_000,
                file_count: 1,
                mtime: 0,
            },
        );
        after.add_child(
            a_src,
            "main.rs".into(),
            NodeKind::File,
            heft_core::tree::EntryStats {
                logical_size: 500,
                allocated_size: 4_000,
                file_count: 1,
                mtime: 0,
            },
        );
        after.finalize_sizes();

        let s1 = HostSnapshot::capture(
            heft_core::HostId::LOCAL,
            "mac",
            "s1",
            heft_core::snapshot::CaptureData {
                disk: Some(&before),
                telemetry: None,
                telemetry_history: vec![],
            },
            SnapshotScope::disk_only(),
            10_000,
        );
        let s2 = HostSnapshot::capture(
            heft_core::HostId::LOCAL,
            "mac",
            "s2",
            heft_core::snapshot::CaptureData {
                disk: Some(&after),
                telemetry: None,
                telemetry_history: vec![],
            },
            SnapshotScope::disk_only(),
            10_000,
        );
        let diff = diff_snapshots(&s1, &s2);

        let route = LensRoute {
            arrange: vec!["Care".into(), "Project".into()],
            filters: BTreeMap::new(),
        };
        let vtree = project_diff_tree(&diff, &clf, &route, ChangeMetric::Growth, 6);
        assert_eq!(vtree.nodes[0].size, 19_000);
        let first_bucket = &vtree.nodes[vtree.nodes[0].children[0]];
        assert_eq!(first_bucket.label, "Regenerable");
        assert_eq!(first_bucket.size, 15_000);
        assert_eq!(
            first_bucket.marks.get("delta").map(String::as_str),
            Some("15000")
        );
    }

    #[test]
    fn test_project_process_diff_through_multi_lens() {
        use heft_core::resources::{CpuSnapshot, HostInfo, MemorySnapshot, TelemetrySnapshot};
        use heft_core::snapshot::{HostSnapshot, SnapshotScope, diff_snapshots};

        let cfg = starter_config("/Users/example");
        let clf = LensClassifier::compile(&cfg, ResourceKind::Memory).unwrap();

        let make_tel = |mem: u64, cpu: f32| TelemetrySnapshot {
            timestamp_ms: 1,
            host: HostInfo {
                id: heft_core::HostId::LOCAL,
                label: "Mac".into(),
                hostname: "mac".into(),
                os: "macos".into(),
                arch: "aarch64".into(),
                cpu_brand: "M".into(),
                core_count: 8,
                total_memory: 16_000_000_000,
                boot_id: None,
                is_remote: false,
            },
            cpu: CpuSnapshot {
                total_pct: cpu,
                per_core_pct: vec![cpu; 8],
                load_avg: [1.0, 1.0, 1.0],
            },
            memory: MemorySnapshot {
                total_bytes: 16_000_000_000,
                used_bytes: mem,
                available_bytes: 16_000_000_000 - mem,
                swap_total: 0,
                swap_used: 0,
                pressure: None,
            },
            volumes: vec![],
            processes: vec![ProcessInfo {
                start_time: None,
                pid: 42,
                ppid: None,
                name: "cargo".into(),
                exe: Some("/Users/example/.cargo/bin/cargo".into()),
                cwd: Some("/Users/example/repos/heft".into()),
                cpu_pct: cpu,
                rss_bytes: mem,
                footprint_bytes: None,
                status: "Run".into(),
                user: None,
            }],
        };

        let s1 = HostSnapshot::capture(
            heft_core::HostId::LOCAL,
            "mac",
            "before",
            heft_core::snapshot::CaptureData {
                disk: None,
                telemetry: Some(make_tel(100_000_000, 5.0)),
                telemetry_history: vec![],
            },
            SnapshotScope::telemetry_only(),
            0,
        );
        let s2 = HostSnapshot::capture(
            heft_core::HostId::LOCAL,
            "mac",
            "after",
            heft_core::snapshot::CaptureData {
                disk: None,
                telemetry: Some(make_tel(400_000_000, 35.0)),
                telemetry_history: vec![],
            },
            SnapshotScope::telemetry_only(),
            0,
        );
        let diff = diff_snapshots(&s1, &s2);
        let route = LensRoute {
            arrange: vec!["Tool".into(), "Project".into()],
            filters: BTreeMap::new(),
        };
        let vtree = project_process_diff_tree(
            &diff,
            &clf,
            &route,
            ProcessMetric::Memory,
            ChangeMetric::Growth,
        );
        assert_eq!(vtree.nodes[0].size, 300_000_000);
        assert!(!vtree.nodes[0].children.is_empty());
        assert_eq!(
            vtree.nodes[0].marks.get("delta").map(String::as_str),
            Some("300000000")
        );
    }
}

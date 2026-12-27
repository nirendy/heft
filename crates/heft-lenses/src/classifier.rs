use crate::rules::{
    CompiledDimension, RuleHit, applicable_dimensions, compile_dimension, order_dimensions,
};
use crate::types::{
    CoverageAudit, DimensionCoverage, LensConfig, LensConflict, LensExplainRow, LensGap,
    ResourceKind,
};
use anyhow::Result;
use heft_core::format::{collapse_home, normalize_path};
use heft_core::resources::ProcessInfo;
use heft_core::tree::{DiskTree, NodeId, NodeKind};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone)]
struct ResolvedMark {
    mark: String,
    rule: String,
    at: String,
}

#[derive(Debug, Clone)]
pub struct LensClassifier {
    home: String,
    dims: Vec<CompiledDimension>,
}

impl LensClassifier {
    pub fn compile(config: &LensConfig, resource: ResourceKind) -> Result<Self> {
        let applicable = applicable_dimensions(&config.dimensions, resource);
        let ordered = order_dimensions(&applicable)?;
        let mut dims = Vec::with_capacity(ordered.len());
        for def in &ordered {
            dims.push(compile_dimension(def, &config.home)?);
        }
        Ok(Self {
            home: config.home.clone(),
            dims,
        })
    }

    pub(super) fn supports(&self, dimension: &str) -> bool {
        self.dims.iter().any(|dim| dim.name == dimension)
    }

    fn resolve_path_chain(
        &self,
        raw_path: &str,
        conflicts: Option<&mut Vec<LensConflict>>,
    ) -> BTreeMap<String, ResolvedMark> {
        let norm = normalize_path(raw_path);
        let ancestors = path_ancestors(&norm);
        let mut resolved: BTreeMap<String, ResolvedMark> = BTreeMap::new();
        let mut conflicts = conflicts;

        for ancestor in ancestors {
            let parent = parent_of(&ancestor);
            let name = base_name(&ancestor);

            for dim in &self.dims {
                if dim.derive.is_some() {
                    continue;
                }
                let mut hits: Vec<RuleHit> = Vec::new();
                if let Some(hit) = dim.exact.get(&ancestor) {
                    hits.push(hit.clone());
                }
                if let Some(parent_path) = parent
                    && dim.each_parents.contains(parent_path)
                {
                    hits.push(RuleHit {
                        mark: name.to_string(),
                        rule: format!("each {}/*", collapse_home(parent_path, &self.home)),
                    });
                }
                if let Some(hit) = dim.names.get(name) {
                    hits.push(hit.clone());
                }
                for glob in &dim.globs {
                    if glob.matcher.is_match(&ancestor) {
                        hits.push(glob.hit.clone());
                    }
                }
                if hits.is_empty() {
                    continue;
                }

                if let Some(ref mut conflict_out) = conflicts {
                    let distinct: BTreeSet<String> = hits.iter().map(|h| h.mark.clone()).collect();
                    if distinct.len() > 1 {
                        conflict_out.push(LensConflict {
                            dimension: dim.name.clone(),
                            path: ancestor.clone(),
                            marks: distinct.into_iter().collect(),
                        });
                    }
                }

                let first_hit = &hits[0];
                resolved.insert(
                    dim.name.clone(),
                    ResolvedMark {
                        mark: first_hit.mark.clone(),
                        rule: first_hit.rule.clone(),
                        at: ancestor.clone(),
                    },
                );
            }
        }

        resolved
    }

    fn apply_derived(&self, resolved: &BTreeMap<String, ResolvedMark>) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for dim in &self.dims {
            if let Some(r) = resolved.get(&dim.name) {
                out.insert(dim.name.clone(), r.mark.clone());
            } else if let Some(derive) = &dim.derive
                && let Some(src_mark) = out.get(&derive.from)
                && let Some(mapped) = derive.map.get(src_mark)
            {
                out.insert(dim.name.clone(), mapped.clone());
            }
        }
        out
    }

    pub fn classify_path(&self, path: &str) -> BTreeMap<String, String> {
        let resolved = self.resolve_path_chain(path, None);
        self.apply_derived(&resolved)
    }

    pub fn explain_path(&self, path: &str) -> Vec<LensExplainRow> {
        let resolved = self.resolve_path_chain(path, None);
        let final_marks = self.apply_derived(&resolved);

        self.dims
            .iter()
            .map(|dim| {
                if let Some(direct) = resolved.get(&dim.name) {
                    LensExplainRow {
                        dimension: dim.name.clone(),
                        mark: Some(direct.mark.clone()),
                        rule: Some(direct.rule.clone()),
                        set_at: Some(direct.at.clone()),
                        derived_from: None,
                    }
                } else if let Some(derive) = &dim.derive {
                    let mapped = final_marks.get(&dim.name).cloned();
                    let src_val = final_marks.get(&derive.from).cloned();
                    LensExplainRow {
                        dimension: dim.name.clone(),
                        mark: mapped.clone(),
                        rule: mapped.as_ref().map(|_| {
                            format!(
                                "derived from {} = {}",
                                derive.from,
                                src_val.as_deref().unwrap_or("")
                            )
                        }),
                        set_at: None,
                        derived_from: Some(derive.from.clone()),
                    }
                } else {
                    LensExplainRow {
                        dimension: dim.name.clone(),
                        mark: None,
                        rule: None,
                        set_at: None,
                        derived_from: None,
                    }
                }
            })
            .collect()
    }

    pub fn classify_process(&self, proc: &ProcessInfo) -> BTreeMap<String, String> {
        let mut resolved = proc
            .exe
            .as_deref()
            .map(|exe| self.resolve_path_chain(exe, None))
            .unwrap_or_default();

        if let Some(cwd) = proc.cwd.as_deref() {
            let cwd_resolved = self.resolve_path_chain(cwd, None);
            for (dim, val) in cwd_resolved {
                resolved.entry(dim).or_insert(val);
            }
        }

        for dim in &self.dims {
            if dim.derive.is_none()
                && !resolved.contains_key(&dim.name)
                && let Some(hit) = dim.names.get(&proc.name)
            {
                resolved.insert(
                    dim.name.clone(),
                    ResolvedMark {
                        mark: hit.mark.clone(),
                        rule: hit.rule.clone(),
                        at: proc.name.clone(),
                    },
                );
            }
        }

        self.apply_derived(&resolved)
    }

    pub fn explain_process(&self, proc: &ProcessInfo) -> Vec<LensExplainRow> {
        let mut resolved = proc
            .exe
            .as_deref()
            .map(|exe| self.resolve_path_chain(exe, None))
            .unwrap_or_default();
        if let Some(cwd) = proc.cwd.as_deref() {
            let cwd_resolved = self.resolve_path_chain(cwd, None);
            for (dim, val) in cwd_resolved {
                resolved.entry(dim).or_insert(val);
            }
        }
        let final_marks = self.apply_derived(&resolved);
        self.dims
            .iter()
            .map(|dim| {
                if let Some(direct) = resolved.get(&dim.name) {
                    LensExplainRow {
                        dimension: dim.name.clone(),
                        mark: Some(direct.mark.clone()),
                        rule: Some(direct.rule.clone()),
                        set_at: Some(direct.at.clone()),
                        derived_from: None,
                    }
                } else if let Some(derive) = &dim.derive {
                    let mapped = final_marks.get(&dim.name).cloned();
                    LensExplainRow {
                        dimension: dim.name.clone(),
                        mark: mapped.clone(),
                        rule: mapped
                            .as_ref()
                            .map(|_| format!("derived from {}", derive.from)),
                        set_at: None,
                        derived_from: Some(derive.from.clone()),
                    }
                } else {
                    LensExplainRow {
                        dimension: dim.name.clone(),
                        mark: None,
                        rule: None,
                        set_at: None,
                        derived_from: None,
                    }
                }
            })
            .collect()
    }

    pub fn audit_disk_tree(&self, tree: &DiskTree) -> CoverageAudit {
        let atoms = extract_disk_atoms(tree, self);
        let mut total_bytes = 0u64;
        let mut any_marked_bytes = 0u64;

        let mut per_dim_totals: HashMap<&str, HashMap<Option<String>, (u64, u64)>> = HashMap::new();
        let mut per_dim_gaps: HashMap<&str, HashMap<String, (u64, u64)>> = HashMap::new();
        for dim in &self.dims {
            per_dim_totals.insert(dim.name.as_str(), HashMap::new());
            per_dim_gaps.insert(dim.name.as_str(), HashMap::new());
        }

        let mut conflicts = Vec::new();
        let mut seen_conflict_keys = HashSet::new();

        for atom in &atoms {
            total_bytes = total_bytes.saturating_add(atom.bytes);
            if !atom.marks.is_empty() {
                any_marked_bytes = any_marked_bytes.saturating_add(atom.bytes);
            }
            for dim in &self.dims {
                let mark = atom.marks.get(&dim.name).cloned();
                let entry = per_dim_totals
                    .get_mut(dim.name.as_str())
                    .unwrap()
                    .entry(mark.clone())
                    .or_insert((0, 0));
                entry.0 = entry.0.saturating_add(atom.bytes);
                entry.1 = entry.1.saturating_add(atom.count);

                if mark.is_none() {
                    let rollup = gap_rollup_key(&atom.path, &self.home);
                    let gap = per_dim_gaps
                        .get_mut(dim.name.as_str())
                        .unwrap()
                        .entry(rollup)
                        .or_insert((0, 0));
                    gap.0 = gap.0.saturating_add(atom.bytes);
                    gap.1 = gap.1.saturating_add(atom.count);
                }
            }
        }

        for node in &tree.nodes {
            if matches!(node.kind, NodeKind::Dir | NodeKind::Mount) {
                let path = tree.full_path(node.id);
                let mut node_conflicts = Vec::new();
                let _ = self.resolve_path_chain(&path, Some(&mut node_conflicts));
                for c in node_conflicts {
                    let key = (c.dimension.clone(), c.path.clone());
                    if seen_conflict_keys.insert(key) {
                        conflicts.push(c);
                        if conflicts.len() >= 40 {
                            break;
                        }
                    }
                }
                if conflicts.len() >= 40 {
                    break;
                }
            }
        }

        let dimensions = self
            .dims
            .iter()
            .map(|dim| {
                let totals_map = per_dim_totals.remove(dim.name.as_str()).unwrap_or_default();
                let mut covered_bytes = 0u64;
                let mut mark_totals: Vec<(Option<String>, u64, u64)> = totals_map
                    .into_iter()
                    .map(|(m, (b, c))| {
                        if m.is_some() {
                            covered_bytes = covered_bytes.saturating_add(b);
                        }
                        (m, b, c)
                    })
                    .collect();
                mark_totals.sort_by_key(|item| std::cmp::Reverse(item.1));

                let mut top_gaps: Vec<LensGap> = per_dim_gaps
                    .remove(dim.name.as_str())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(path, (bytes, count))| LensGap { path, bytes, count })
                    .collect();
                top_gaps.sort_by_key(|item| std::cmp::Reverse(item.bytes));
                top_gaps.truncate(25);

                DimensionCoverage {
                    dimension: dim.name.clone(),
                    covered_bytes,
                    total_bytes,
                    mark_totals,
                    top_gaps,
                }
            })
            .collect();

        CoverageAudit {
            total_bytes,
            any_marked_bytes,
            dimensions,
            conflicts,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DiskAtom {
    pub path: String,
    pub bytes: u64,
    pub count: u64,
    pub marks: BTreeMap<String, String>,
}

pub fn extract_disk_atoms(tree: &DiskTree, classifier: &LensClassifier) -> Vec<DiskAtom> {
    let mut atoms = Vec::new();
    let mut stack: Vec<(NodeId, BTreeMap<String, ResolvedMark>)> = Vec::new();

    let root_path = tree.full_path(tree.root);
    let root_resolved = classifier.resolve_path_chain(&root_path, None);
    stack.push((tree.root, root_resolved));

    while let Some((id, parent_resolved)) = stack.pop() {
        let children = tree.children(id);
        if children.is_empty() {
            let node = tree.get(id);
            if node.allocated_size > 0 {
                atoms.push(DiskAtom {
                    path: tree.full_path(id),
                    bytes: node.allocated_size,
                    count: node.file_count.max(1),
                    marks: classifier.apply_derived(&parent_resolved),
                });
            }
            continue;
        }

        for child_id in children {
            let child = tree.get(child_id);
            if child.allocated_size == 0 {
                continue;
            }
            let child_path = tree.full_path(child_id);
            if matches!(child.kind, NodeKind::Dir | NodeKind::Mount) {
                let child_resolved = step_resolve(
                    classifier,
                    &parent_resolved,
                    &child_path,
                    &child.name,
                    &tree.full_path(id),
                );
                stack.push((child_id, child_resolved));
            } else {
                let child_resolved = step_resolve(
                    classifier,
                    &parent_resolved,
                    &child_path,
                    &child.name,
                    &tree.full_path(id),
                );
                atoms.push(DiskAtom {
                    path: child_path,
                    bytes: child.allocated_size,
                    count: child.file_count.max(1),
                    marks: classifier.apply_derived(&child_resolved),
                });
            }
        }
    }

    atoms
}

fn step_resolve(
    classifier: &LensClassifier,
    parent_resolved: &BTreeMap<String, ResolvedMark>,
    child_path: &str,
    name: &str,
    parent_path: &str,
) -> BTreeMap<String, ResolvedMark> {
    let mut next = parent_resolved.clone();
    for dim in &classifier.dims {
        if dim.derive.is_some() {
            continue;
        }
        let mut hit: Option<RuleHit> = None;
        if let Some(h) = dim.exact.get(child_path) {
            hit = Some(h.clone());
        } else if dim.each_parents.contains(parent_path) {
            hit = Some(RuleHit {
                mark: name.to_string(),
                rule: format!("each {}/*", collapse_home(parent_path, &classifier.home)),
            });
        } else if let Some(h) = dim.names.get(name) {
            hit = Some(h.clone());
        } else {
            for glob in &dim.globs {
                if glob.matcher.is_match(child_path) {
                    hit = Some(glob.hit.clone());
                    break;
                }
            }
        }
        if let Some(h) = hit {
            next.insert(
                dim.name.clone(),
                ResolvedMark {
                    mark: h.mark,
                    rule: h.rule,
                    at: child_path.to_string(),
                },
            );
        }
    }
    next
}

fn path_ancestors(path: &str) -> Vec<String> {
    if path == "/" {
        return vec!["/".to_string()];
    }
    let mut out = vec!["/".to_string()];
    let mut cur = String::new();
    for seg in path
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
    {
        cur.push('/');
        cur.push_str(seg);
        out.push(cur.clone());
    }
    out
}

fn parent_of(path: &str) -> Option<&str> {
    if path == "/" {
        return None;
    }
    match path.rfind('/') {
        Some(0) => Some("/"),
        Some(idx) => Some(&path[..idx]),
        None => None,
    }
}

fn base_name(path: &str) -> &str {
    if path == "/" {
        "/"
    } else {
        path.rsplit('/').next().unwrap_or(path)
    }
}

fn gap_rollup_key(path: &str, home: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    let keep = if !home.is_empty() && path.starts_with(&format!("{home}/")) {
        5
    } else {
        4
    };
    let slice = &parts[..parts.len().min(keep)];
    let joined = slice.join("/");
    if joined.is_empty() {
        "/".to_string()
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DeriveRule, DimensionDef, DimensionPolicy};

    #[test]
    fn test_classifier_inheritance_each_and_derive() {
        let config = LensConfig {
            home: "/Users/example".into(),
            dimensions: vec![
                DimensionDef {
                    dimension: "Project".into(),
                    policy: DimensionPolicy::default(),
                    marks: BTreeMap::new(),
                    each: vec!["~/repos/*".into()],
                    derive: None,
                },
                DimensionDef {
                    dimension: "Material".into(),
                    policy: DimensionPolicy::default(),
                    marks: BTreeMap::from([
                        ("Build Artifacts".into(), vec!["**/target/**".into()]),
                        ("Source".into(), vec!["~/repos/*".into()]),
                    ]),
                    each: vec![],
                    derive: None,
                },
                DimensionDef {
                    dimension: "Care".into(),
                    policy: DimensionPolicy::default(),
                    marks: BTreeMap::new(),
                    each: vec![],
                    derive: Some(DeriveRule {
                        from: "Material".into(),
                        map: BTreeMap::from([
                            ("Build Artifacts".into(), "Regenerable".into()),
                            ("Source".into(), "Important".into()),
                        ]),
                    }),
                },
            ],
            views: vec![],
        };

        let clf = LensClassifier::compile(&config, ResourceKind::Disk).unwrap();
        let marks = clf.classify_path("/Users/example/repos/heft/target/debug/heft");
        assert_eq!(marks.get("Project").map(String::as_str), Some("heft"));
        assert_eq!(
            marks.get("Material").map(String::as_str),
            Some("Build Artifacts")
        );
        assert_eq!(marks.get("Care").map(String::as_str), Some("Regenerable"));

        let explain = clf.explain_path("/Users/example/repos/heft/target/debug/heft");
        assert_eq!(explain.len(), 3);
        assert!(
            explain
                .iter()
                .any(|r| r.dimension == "Care" && r.derived_from.as_deref() == Some("Material"))
        );
    }

    #[test]
    fn test_process_classification_exe_and_cwd() {
        let config = LensConfig {
            home: "/Users/example".into(),
            dimensions: vec![
                DimensionDef {
                    dimension: "Tool".into(),
                    policy: DimensionPolicy::default(),
                    marks: BTreeMap::from([(
                        "Rust".into(),
                        vec!["**/cargo*".into(), "**/.cargo/**".into()],
                    )]),
                    each: vec![],
                    derive: None,
                },
                DimensionDef {
                    dimension: "Project".into(),
                    policy: DimensionPolicy::default(),
                    marks: BTreeMap::new(),
                    each: vec!["~/repos/*".into()],
                    derive: None,
                },
            ],
            views: vec![],
        };
        let clf = LensClassifier::compile(&config, ResourceKind::Cpu).unwrap();
        let proc = ProcessInfo {
            start_time: None,
            pid: 42,
            ppid: Some(1),
            name: "cargo".into(),
            exe: Some("/Users/example/.cargo/bin/cargo".into()),
            cwd: Some("/Users/example/repos/heft".into()),
            cpu_pct: 120.0,
            rss_bytes: 1024 * 1024,
            footprint_bytes: None,
            status: "Run".into(),
            user: None,
        };
        let marks = clf.classify_process(&proc);
        assert_eq!(marks.get("Tool").map(String::as_str), Some("Rust"));
        assert_eq!(marks.get("Project").map(String::as_str), Some("heft"));
    }
}

use crate::rules::{CompiledDimension, applicable_dimensions, compile_dimension, order_dimensions};
use crate::types::{
    CoverageAudit, DimensionCoverage, LensConfig, LensConflict, LensExplainRow, LensGap,
};
use anyhow::Result;
use heft_core::Resource;
use heft_core::format::normalize_path;
use heft_core::resources::ProcessInfo;
use heft_core::tree::{DiskTree, NodeId, NodeKind};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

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
    pub fn compile(config: &LensConfig, resource: Resource) -> Result<Self> {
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

    pub fn narrowed_to<'a>(&self, wanted: impl Iterator<Item = &'a str>) -> Self {
        let mut wanted: BTreeSet<&str> = wanted.collect();
        for dim in self.dims.iter().rev() {
            if wanted.contains(dim.name.as_str()) {
                wanted.extend(dim.derive.iter().map(|derive| derive.from.as_str()));
            }
        }
        let is_wanted = |dim: &&CompiledDimension| wanted.contains(dim.name.as_str());
        Self {
            home: self.home.clone(),
            dims: self.dims.iter().filter(is_wanted).cloned().collect(),
        }
    }

    fn resolve_path_chain(&self, raw_path: &str) -> BTreeMap<String, ResolvedMark> {
        let mut resolved = Cow::Owned(BTreeMap::new());
        for ancestor in path_ancestors(&normalize_path(raw_path)) {
            self.step(&mut resolved, &ancestor);
        }
        resolved.into_owned()
    }

    fn conflicts_at<'a>(&'a self, path: &'a str) -> impl Iterator<Item = LensConflict> + 'a {
        self.dims.iter().filter_map(move |dim| {
            Some(LensConflict {
                dimension: dim.name.clone(),
                path: path.to_string(),
                marks: dim.conflicting_marks(path)?,
            })
        })
    }

    fn step(&self, resolved: &mut Cow<'_, BTreeMap<String, ResolvedMark>>, path: &str) {
        for dim in &self.dims {
            if let Some(hit) = dim.resolve(path, &self.home) {
                resolved.to_mut().insert(
                    dim.name.clone(),
                    ResolvedMark {
                        mark: hit.mark,
                        rule: hit.rule,
                        at: path.to_string(),
                    },
                );
            }
        }
    }

    fn apply_derived(&self, resolved: &BTreeMap<String, ResolvedMark>) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for dim in &self.dims {
            let derived = dim
                .derive
                .as_ref()
                .and_then(|derive| derive.map.get(out.get(&derive.from)?));
            if let Some(mark) = derived.or_else(|| resolved.get(&dim.name).map(|r| &r.mark)) {
                out.insert(dim.name.clone(), mark.clone());
            }
        }
        out
    }

    pub fn classify_path(&self, path: &str) -> BTreeMap<String, String> {
        let resolved = self.resolve_path_chain(path);
        self.apply_derived(&resolved)
    }

    pub fn explain_path(&self, path: &str) -> Vec<LensExplainRow> {
        self.explain(&self.resolve_path_chain(path))
    }

    fn explain(&self, resolved: &BTreeMap<String, ResolvedMark>) -> Vec<LensExplainRow> {
        let marks = self.apply_derived(resolved);
        self.dims
            .iter()
            .map(|dim| {
                let source = dim.derive.as_ref().and_then(|derive| {
                    let mark = marks.get(&derive.from)?;
                    derive
                        .map
                        .contains_key(mark)
                        .then(|| format!("derived from {} = {mark}", derive.from))
                });
                let direct = resolved.get(&dim.name).filter(|_| source.is_none());
                LensExplainRow {
                    dimension: dim.name.clone(),
                    mark: marks.get(&dim.name).cloned(),
                    rule: source.or_else(|| direct.map(|r| r.rule.clone())),
                    set_at: direct.map(|r| r.at.clone()),
                    derived_from: dim.derive.as_ref().map(|derive| derive.from.clone()),
                }
            })
            .collect()
    }

    pub fn classify_process(&self, proc: &ProcessInfo) -> BTreeMap<String, String> {
        self.apply_derived(&self.resolve_process(proc))
    }

    pub fn explain_process(&self, proc: &ProcessInfo) -> Vec<LensExplainRow> {
        self.explain(&self.resolve_process(proc))
    }

    fn resolve_process(&self, proc: &ProcessInfo) -> BTreeMap<String, ResolvedMark> {
        let mut resolved = BTreeMap::new();
        for path in [proc.exe.as_deref(), proc.cwd.as_deref()]
            .into_iter()
            .flatten()
        {
            for (dim, mark) in self.resolve_path_chain(path) {
                resolved.entry(dim).or_insert(mark);
            }
        }
        for dim in &self.dims {
            if let Some(hit) = dim.names.get(&proc.name) {
                resolved
                    .entry(dim.name.clone())
                    .or_insert_with(|| ResolvedMark {
                        mark: hit.mark.clone(),
                        rule: hit.rule.clone(),
                        at: proc.name.clone(),
                    });
            }
        }
        resolved
    }

    pub fn audit_disk_tree(&self, tree: &DiskTree) -> CoverageAudit {
        let mut groups: HashMap<*const BTreeMap<String, String>, MarkGroup> = HashMap::new();
        visit_disk_atoms(tree, tree.root, self, |atom| {
            let group = groups
                .entry(Arc::as_ptr(&atom.marks))
                .or_insert_with(|| MarkGroup {
                    marks: atom.marks.clone(),
                    ..MarkGroup::default()
                });
            group.bytes = group.bytes.saturating_add(atom.bytes);
            group.count = group.count.saturating_add(atom.count);
            let folder = gap_rollup_key(&atom.path, &self.home);
            let gap = match group.folders.get_mut(folder) {
                Some(gap) => gap,
                None => group.folders.entry(folder.to_string()).or_default(),
            };
            gap.0 = gap.0.saturating_add(atom.bytes);
            gap.1 = gap.1.saturating_add(atom.count);
        });

        let mut tally = Tally::default();
        let mut per_dim_gaps: HashMap<&str, HashMap<String, (u64, u64)>> = HashMap::new();
        for group in groups.values() {
            let marks = &group.marks;
            tally.add(&self.dims, marks, group.bytes, group.count);
            for dim in &self.dims {
                if !marks.contains_key(&dim.name) {
                    let gaps = per_dim_gaps.entry(dim.name.as_str()).or_default();
                    for (folder, (bytes, count)) in &group.folders {
                        let gap = gaps.entry(folder.clone()).or_default();
                        gap.0 = gap.0.saturating_add(*bytes);
                        gap.1 = gap.1.saturating_add(*count);
                    }
                }
            }
        }

        let root_path = tree.full_path(tree.root);
        let mut conflicts: Vec<LensConflict> = Vec::new();
        let mut look = |path: &str| {
            for conflict in self.conflicts_at(path) {
                let same = conflicts
                    .iter()
                    .filter(|c| c.dimension == conflict.dimension);
                if same.count() < MAX_CONFLICTS {
                    conflicts.push(conflict);
                }
            }
        };
        path_ancestors(&root_path)
            .iter()
            .for_each(|path| look(path));
        for node in tree.nodes.iter().filter(|n| n.id != tree.root) {
            if matches!(node.kind, NodeKind::Dir | NodeKind::Mount) {
                look(&tree.full_path(node.id));
            }
        }

        let mut audit = tally.audit(&self.dims);
        for dim in &mut audit.dimensions {
            let gaps = per_dim_gaps.remove(dim.dimension.as_str());
            let gaps = gaps.unwrap_or_default().into_iter();
            dim.top_gaps = gaps
                .map(|(path, (bytes, count))| LensGap { path, bytes, count })
                .collect();
            dim.top_gaps
                .sort_by_key(|item| std::cmp::Reverse(item.bytes));
            dim.top_gaps.truncate(25);
        }
        CoverageAudit { conflicts, ..audit }
    }

    pub fn audit_marks<'a>(
        &self,
        used: impl Iterator<Item = (&'a BTreeMap<String, String>, u64)>,
    ) -> CoverageAudit {
        let mut tally = Tally::default();
        used.for_each(|(marks, used)| tally.add(&self.dims, marks, used, 1));
        tally.audit(&self.dims)
    }
}

#[derive(Default)]
struct Tally<'a> {
    total_bytes: u64,
    any_marked_bytes: u64,
    marks: HashMap<&'a str, HashMap<Option<String>, (u64, u64)>>,
}

impl<'a> Tally<'a> {
    fn add(
        &mut self,
        dims: &'a [CompiledDimension],
        marks: &BTreeMap<String, String>,
        bytes: u64,
        count: u64,
    ) {
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        if !marks.is_empty() {
            self.any_marked_bytes = self.any_marked_bytes.saturating_add(bytes);
        }
        for dim in dims {
            let totals = self.marks.entry(&dim.name).or_default();
            let total = totals.entry(marks.get(&dim.name).cloned()).or_default();
            total.0 = total.0.saturating_add(bytes);
            total.1 = total.1.saturating_add(count);
        }
    }

    fn audit(mut self, dims: &[CompiledDimension]) -> CoverageAudit {
        let coverage = |dim: &CompiledDimension| {
            let totals = self.marks.remove(dim.name.as_str()).unwrap_or_default();
            let mut mark_totals: Vec<_> = totals
                .into_iter()
                .map(|(mark, (bytes, count))| (mark, bytes, count))
                .collect();
            mark_totals.sort_by_key(|item| std::cmp::Reverse(item.1));
            let marked = mark_totals.iter().filter(|(mark, ..)| mark.is_some());
            DimensionCoverage {
                dimension: dim.name.clone(),
                covered_bytes: marked.fold(0, |sum, (_, bytes, _)| sum.saturating_add(*bytes)),
                total_bytes: self.total_bytes,
                mark_totals,
                top_gaps: Vec::new(),
            }
        };
        CoverageAudit {
            dimensions: dims.iter().map(coverage).collect(),
            total_bytes: self.total_bytes,
            any_marked_bytes: self.any_marked_bytes,
            conflicts: Vec::new(),
        }
    }
}

const MAX_CONFLICTS: usize = 40;

#[derive(Default)]
struct MarkGroup {
    marks: Arc<BTreeMap<String, String>>,
    bytes: u64,
    count: u64,
    folders: HashMap<String, (u64, u64)>,
}

#[derive(Debug, Clone)]
pub struct DiskAtom {
    pub path: String,
    pub bytes: u64,
    pub count: u64,
    pub marks: Arc<BTreeMap<String, String>>,
}

pub struct FolderMarks {
    resolved: BTreeMap<String, ResolvedMark>,
    pub marks: Arc<BTreeMap<String, String>>,
}

impl FolderMarks {
    fn new(classifier: &LensClassifier, resolved: BTreeMap<String, ResolvedMark>) -> Rc<Self> {
        Rc::new(Self {
            marks: Arc::new(classifier.apply_derived(&resolved)),
            resolved,
        })
    }

    pub fn at(classifier: &LensClassifier, path: &str) -> Rc<Self> {
        Self::new(classifier, classifier.resolve_path_chain(path))
    }

    pub fn enter(self: &Rc<Self>, classifier: &LensClassifier, path: &str) -> Rc<Self> {
        let mut resolved = Cow::Borrowed(&self.resolved);
        classifier.step(&mut resolved, path);
        match resolved {
            Cow::Borrowed(_) => self.clone(),
            Cow::Owned(resolved) => Self::new(classifier, resolved),
        }
    }
}

pub fn extract_disk_atoms(
    tree: &DiskTree,
    folder: NodeId,
    classifier: &LensClassifier,
) -> Vec<DiskAtom> {
    let mut atoms = Vec::new();
    visit_disk_atoms(tree, folder, classifier, |atom| atoms.push(atom));
    atoms
}

fn visit_disk_atoms(
    tree: &DiskTree,
    folder: NodeId,
    classifier: &LensClassifier,
    mut visit: impl FnMut(DiskAtom),
) {
    let root_path = tree.full_path(folder);
    let root_marks = FolderMarks::at(classifier, &root_path);
    let mut stack = vec![(folder, root_path, root_marks)];

    while let Some((id, path, folder)) = stack.pop() {
        let node = tree.get(id);
        let children = tree.children(id);
        if children.is_empty() {
            if node.allocated_size > 0 {
                visit(DiskAtom {
                    path,
                    bytes: node.allocated_size,
                    count: node.file_count.max(1),
                    marks: folder.marks.clone(),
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
            let child_marks = if child.kind == NodeKind::SmallFiles {
                folder.clone()
            } else {
                folder.enter(classifier, &child_path)
            };
            if matches!(child.kind, NodeKind::Dir | NodeKind::Mount) {
                stack.push((child_id, child_path, child_marks));
            } else {
                visit(DiskAtom {
                    path: child_path,
                    bytes: child.allocated_size,
                    count: child.file_count.max(1),
                    marks: child_marks.marks.clone(),
                });
            }
        }
    }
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

fn gap_rollup_key<'a>(path: &'a str, home: &str) -> &'a str {
    let inside_home = !home.is_empty()
        && path
            .strip_prefix(home)
            .is_some_and(|rest| rest.starts_with('/'));
    let levels = if inside_home { 4 } else { 3 };
    path.match_indices('/')
        .nth(levels)
        .map_or(path, |(end, _)| &path[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DeriveRule, DimensionDef, DimensionPolicy};

    #[test]
    fn test_classifier_inheritance_each_and_derive() {
        let config = LensConfig {
            covers: Default::default(),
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

        let clf = LensClassifier::compile(&config, Resource::Disk).unwrap();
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
    fn derived_dimensions_fall_back_to_their_own_rules() {
        let dimension = |name: &str, derive, marks, each: &[&str]| DimensionDef {
            dimension: name.into(),
            policy: DimensionPolicy::default(),
            marks,
            each: each.iter().map(|rule| rule.to_string()).collect(),
            derive,
        };
        let config = LensConfig {
            covers: Default::default(),
            home: "/Users/example".into(),
            dimensions: vec![
                dimension(
                    "Tool",
                    None,
                    BTreeMap::new(),
                    &["/Applications/*", "/System/Library/Frameworks/*"],
                ),
                dimension(
                    "Activity",
                    Some(DeriveRule {
                        from: "Tool".into(),
                        map: BTreeMap::from([
                            ("Slack.app".into(), "Communication".into()),
                            ("WebKit".into(), "Browsing".into()),
                        ]),
                    }),
                    BTreeMap::from([("System".into(), vec!["/System/**".into()])]),
                    &[],
                ),
            ],
            views: vec![],
        };
        let clf = LensClassifier::compile(&config, Resource::Memory).unwrap();
        let activity = |path: &str| clf.classify_path(path).remove("Activity");
        assert_eq!(
            activity("/Applications/Slack.app/x").as_deref(),
            Some("Communication")
        );
        assert_eq!(
            activity("/System/Library/Frameworks/WebKit.framework/x").as_deref(),
            Some("Browsing")
        );
        assert_eq!(
            activity("/System/Library/Frameworks/Metal.framework/x").as_deref(),
            Some("System")
        );
        assert_eq!(activity("/Applications/Unknown.app"), None);
        let row = clf
            .explain_path("/System/Library/Frameworks/Metal.framework")
            .pop()
            .unwrap();
        assert_eq!(row.rule.as_deref(), Some("/System/**"));
        assert_eq!(row.set_at.as_deref(), Some("/System"));
    }

    #[test]
    fn gaps_roll_up_to_a_readable_folder() {
        let home = "/Users/example";
        for (path, folder) in [
            ("/Users/example/a/b/c/d", "/Users/example/a/b"),
            ("/Users/example/a", "/Users/example/a"),
            ("/opt/tools/lib/x/y", "/opt/tools/lib"),
            ("/", "/"),
        ] {
            assert_eq!(gap_rollup_key(path, home), folder, "{path}");
        }
    }

    #[test]
    fn compacted_files_keep_their_folder_marks() {
        let config = LensConfig {
            covers: Default::default(),
            home: "/Users/example".into(),
            dimensions: vec![DimensionDef {
                dimension: "Tool".into(),
                policy: DimensionPolicy::default(),
                marks: BTreeMap::new(),
                each: vec!["/data/*".into()],
                derive: None,
            }],
            views: vec![],
        };
        let clf = LensClassifier::compile(&config, Resource::Disk).unwrap();
        let mut tree = DiskTree::new("/data");
        tree.add_child(
            0,
            "(9 smaller items)".into(),
            NodeKind::SmallFiles,
            heft_core::tree::EntryStats {
                logical_size: 10,
                allocated_size: 10,
                file_count: 9,
                mtime: 0,
            },
        );
        tree.finalize_sizes();
        assert!(
            extract_disk_atoms(&tree, tree.root, &clf)[0]
                .marks
                .is_empty()
        );
    }

    #[test]
    fn test_process_classification_exe_and_cwd() {
        let config = LensConfig {
            covers: Default::default(),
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
        let clf = LensClassifier::compile(&config, Resource::Cpu).unwrap();
        let proc = ProcessInfo {
            start_time: None,
            pid: 42,
            ppid: Some(1),
            name: "cargo".into(),
            exe: Some("/Users/example/.cargo/bin/cargo".into()),
            cwd: Some("/Users/example/repos/heft".into()),
            cpu_pct: 120.0,
            rss_bytes: 1024 * 1024,
            disk_bytes_per_sec: None,
            footprint_bytes: None,
            status: "Run".into(),
            user: None,
            network: None,
            serves_app: None,
        };
        let marks = clf.classify_process(&proc);
        assert_eq!(marks.get("Tool").map(String::as_str), Some("Rust"));
        assert_eq!(marks.get("Project").map(String::as_str), Some("heft"));
    }
}

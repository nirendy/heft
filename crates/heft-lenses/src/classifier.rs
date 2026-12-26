use crate::explain::{Evidence, Family, ParentMark, PassedOver, RuleMatch, matches_on};
use crate::rules::{
    CompiledDimension, PlacedNote, RuleHit, applicable_dimensions, compile_dimension,
    order_dimensions,
};
use crate::types::{
    CoverageAudit, DimensionCoverage, LensConfig, LensConflict, LensExplainRow, LensGap,
};
use anyhow::Result;
use heft_core::format::normalize_path;
use heft_core::resources::ProcessInfo;
use heft_core::tree::{DiskTree, NodeId, NodeKind};
use heft_core::{HostId, Resource};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

type Resolved = BTreeMap<String, Arc<RuleHit>>;

#[derive(Debug, Clone, Default)]
pub struct KnownPaths(HashMap<String, Arc<Resolved>>);

#[derive(Debug, Clone)]
pub struct LensClassifier {
    home: String,
    dims: Vec<CompiledDimension>,
}

impl LensClassifier {
    pub fn compile(config: &LensConfig, resource: Resource, host: &HostId) -> Result<Self> {
        let applicable = applicable_dimensions(&config.dimensions, resource);
        let ordered = order_dimensions(&applicable)?;
        let mut dims = Vec::with_capacity(ordered.len());
        for def in &ordered {
            dims.push(compile_dimension(def, &config.home, host)?);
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

    fn resolve_path_chain(&self, raw_path: &str) -> Resolved {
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

    fn step(&self, resolved: &mut Cow<'_, Resolved>, path: &str) {
        for dim in &self.dims {
            if let Some(hit) = dim.resolve(path) {
                resolved.to_mut().insert(dim.name.clone(), hit);
            }
        }
    }

    fn apply_derived(&self, resolved: &Resolved) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for dim in &self.dims {
            let derived = dim
                .derive
                .as_ref()
                .and_then(|derive| derive.map.get(out.get(&derive.from)?));
            if let Some(mark) = derived.or_else(|| resolved.get(&dim.name).map(|hit| &hit.mark)) {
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
        let path = normalize_path(path);
        let subject = [(path.as_str(), Evidence::Path)];
        let mut rows = self.explain(|dim| matches_on(dim, &subject, None));
        for (row, dim) in rows.iter_mut().zip(&self.dims) {
            write_notes(row, dim, note_on(dim, &path));
        }
        rows
    }

    pub fn notes(&self, path: &str) -> BTreeMap<String, String> {
        let noted = self.dims.iter().filter(|dim| dim.notes.is_some());
        noted
            .filter_map(|dim| Some((dim.name.clone(), note_on(dim, path)?.text)))
            .collect()
    }

    pub fn note_set_here(&self, dimension: &str, path: &str) -> Option<String> {
        let dim = self.dims.iter().find(|dim| dim.name == dimension)?;
        dim.note(path)
    }

    pub fn note_is_for_others(&self, dimension: &str, path: &str) -> bool {
        let dim = self.dims.iter().find(|dim| dim.name == dimension);
        dim.is_some_and(|dim| !dim.placed_notes(path).is_empty() && dim.note(path).is_none())
    }

    fn explain(&self, find: impl Fn(&CompiledDimension) -> Vec<RuleMatch>) -> Vec<LensExplainRow> {
        let mut marks: HashMap<&str, String> = HashMap::new();
        let mut rows = Vec::with_capacity(self.dims.len());
        for dim in &self.dims {
            let mut rules = find(dim);
            let source = dim.derive.as_ref().and_then(|derive| {
                let mark = marks.get(derive.from.as_str())?;
                Some((derive, mark, derive.map.get(mark)?.clone()))
            });
            if let Some((derive, _, _)) = &source {
                let follows = || PassedOver::FollowsLens {
                    lens: derive.from.clone(),
                };
                let own = rules.iter_mut().filter(|rule| rule.decides());
                own.for_each(|rule| rule.passed_over = Some(follows()));
            }
            let direct = rules.iter().find(|rule| rule.decides());
            let row = LensExplainRow {
                dimension: dim.name.clone(),
                mark: source
                    .as_ref()
                    .map(|(_, _, mark)| mark.clone())
                    .or_else(|| direct.map(|rule| rule.mark.clone())),
                rule: source
                    .as_ref()
                    .map(|(derive, mark, _)| format!("derived from {} = {mark}", derive.from))
                    .or_else(|| direct.map(|rule| rule.rule.clone())),
                set_at: direct.map(|rule| rule.at.clone()),
                derived_from: dim.derive.as_ref().map(|derive| derive.from.clone()),
                note: None,
                note_at: None,
                parent_mark: None,
                rules,
            };
            if let Some(mark) = &row.mark {
                marks.insert(&dim.name, mark.clone());
            }
            rows.push(row);
        }
        rows
    }

    pub fn classify_process(&self, process: &ProcessInfo) -> BTreeMap<String, String> {
        self.apply_derived(&self.resolve_process(process, &mut KnownPaths::default()))
    }

    pub fn classify_processes(
        &self,
        processes: &[ProcessInfo],
        known: &mut KnownPaths,
    ) -> Vec<Arc<BTreeMap<String, String>>> {
        let mut before = std::mem::take(known);
        let mut own: Vec<Resolved> = Vec::with_capacity(processes.len());
        for process in processes {
            for path in paths_of(process) {
                if let Some(kept) = before.0.remove(path) {
                    known.0.insert(path.to_owned(), kept);
                }
            }
            own.push(self.resolve_process(process, known));
        }
        let family = Family::new(processes);
        let inheriting: Vec<&CompiledDimension> =
            self.dims.iter().filter(|dim| dim.from_parent).collect();
        let marks = processes.iter().zip(&own).map(|(process, resolved)| {
            let mut resolved = Cow::Borrowed(resolved);
            for dim in &inheriting {
                if resolved.contains_key(&dim.name) {
                    continue;
                }
                let mut ancestors = family.ancestors(process);
                if let Some(mark) = ancestors.find_map(|index| own[index].get(&dim.name)) {
                    resolved.to_mut().insert(dim.name.clone(), mark.clone());
                }
            }
            Arc::new(self.apply_derived(&resolved))
        });
        marks.collect()
    }

    pub fn explain_process(
        &self,
        process: &ProcessInfo,
        processes: &[ProcessInfo],
    ) -> Vec<LensExplainRow> {
        let family = Family::new(processes);
        let mut rows = self.explain(|dim| {
            let mut found = matches_of(dim, process);
            if dim.from_parent && !found.iter().any(RuleMatch::decides) {
                let parent = mark_of_parent(dim, process, processes, &family);
                found.splice(0..0, parent);
            }
            found
        });
        for (row, dim) in rows.iter_mut().zip(&self.dims) {
            if row.mark.is_none() && dim.derive.is_none() && !dim.from_parent {
                let parent = mark_of_parent(dim, process, processes, &family);
                row.parent_mark = parent.and_then(|rule| match rule.found_by {
                    Evidence::Parent { pid, name } => Some(ParentMark {
                        mark: rule.mark,
                        pid,
                        name,
                    }),
                    _ => None,
                });
            }
            let deciding = row.rules.iter().find(|rule| rule.decides());
            let note = match deciding.map(|rule| rule.path.as_deref()) {
                Some(path) => path.and_then(|path| note_on(dim, path)),
                None => paths_of(process).find_map(|path| note_on(dim, path)),
            };
            write_notes(row, dim, note);
        }
        rows
    }

    fn resolve_process(&self, process: &ProcessInfo, known: &mut KnownPaths) -> Resolved {
        let mut resolved = Resolved::new();
        for path in paths_of(process) {
            let found = match known.0.get(path) {
                Some(found) => found,
                None => {
                    let found = Arc::new(self.resolve_path_chain(path));
                    known.0.entry(path.to_owned()).or_insert(found)
                }
            };
            for (dim, mark) in found.iter() {
                if !resolved.contains_key(dim) {
                    resolved.insert(dim.clone(), mark.clone());
                }
            }
        }
        for dim in &self.dims {
            if !resolved.contains_key(&dim.name)
                && let Some(hit) = dim.rules.named(&process.name).next()
            {
                resolved.insert(dim.name.clone(), hit.clone());
            }
        }
        resolved
    }

    pub fn audit_disk_tree(&self, tree: &DiskTree) -> CoverageAudit {
        let mut total_bytes = 0u64;
        let mut any_marked_bytes = 0u64;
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

        let mut per_dim_totals: HashMap<&str, HashMap<Option<String>, (u64, u64)>> = HashMap::new();
        let mut per_dim_gaps: HashMap<&str, HashMap<String, (u64, u64)>> = HashMap::new();
        for group in groups.values() {
            let marks = &group.marks;
            total_bytes = total_bytes.saturating_add(group.bytes);
            if !marks.is_empty() {
                any_marked_bytes = any_marked_bytes.saturating_add(group.bytes);
            }
            for dim in &self.dims {
                let mark = marks.get(&dim.name).cloned();
                if mark.is_none() {
                    let gaps = per_dim_gaps.entry(dim.name.as_str()).or_default();
                    for (folder, (bytes, count)) in &group.folders {
                        let gap = gaps.entry(folder.clone()).or_default();
                        gap.0 = gap.0.saturating_add(*bytes);
                        gap.1 = gap.1.saturating_add(*count);
                    }
                }
                let totals = per_dim_totals.entry(dim.name.as_str()).or_default();
                let total = totals.entry(mark).or_default();
                total.0 = total.0.saturating_add(group.bytes);
                total.1 = total.1.saturating_add(group.count);
            }
        }

        let root_path = tree.full_path(tree.root);
        let mut conflicts: Vec<LensConflict> = path_ancestors(&root_path)
            .iter()
            .flat_map(|path| self.conflicts_at(path))
            .collect();
        for node in tree.nodes.iter().filter(|n| n.id != tree.root) {
            if conflicts.len() >= MAX_CONFLICTS {
                break;
            }
            if matches!(node.kind, NodeKind::Dir | NodeKind::Mount) {
                conflicts.extend(self.conflicts_at(&tree.full_path(node.id)));
            }
        }
        conflicts.truncate(MAX_CONFLICTS);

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

const MAX_CONFLICTS: usize = 40;

struct NoteHit {
    text: String,
    at: String,
}

fn note_on(dim: &CompiledDimension, path: &str) -> Option<NoteHit> {
    dim.notes.as_ref()?;
    let mut found = None;
    let mut decision: Option<Arc<RuleHit>> = None;
    for at in path_ancestors(&normalize_path(path)) {
        if let Some(here) = dim.resolve(&at) {
            let is_replaced = decision.is_some_and(|before| !before.is_same_decision(&here));
            if is_replaced {
                found = None;
            }
            decision = Some(here);
        }
        if let Some(text) = dim.note(&at) {
            found = Some(NoteHit { text, at });
        }
    }
    found
}

fn write_notes(row: &mut LensExplainRow, dim: &CompiledDimension, note: Option<NoteHit>) {
    for rule in row.rules.iter_mut().filter(|rule| !rule.decides()) {
        if matches!(rule.passed_over, Some(PassedOver::OtherHost { .. })) {
            continue;
        }
        let explains = |placed: &PlacedNote| {
            let explained = dim.explained_rule(&rule.at, placed);
            explained.is_some_and(|hit| hit.mark == rule.mark && hit.rule == rule.rule)
        };
        let mut placed = dim.placed_notes(&rule.at).into_iter();
        rule.note = placed.find(explains).map(|placed| placed.text);
    }
    if let Some(note) = note {
        row.note = Some(note.text);
        row.note_at = Some(note.at);
    }
}

fn paths_of(process: &ProcessInfo) -> impl Iterator<Item = &str> {
    let program = process.exe.as_deref().into_iter();
    program.chain(process.cwd.as_deref())
}

fn matches_of(dim: &CompiledDimension, process: &ProcessInfo) -> Vec<RuleMatch> {
    let program = process.exe.as_deref().map(normalize_path);
    let working = process.cwd.as_deref().map(normalize_path);
    let program = program.as_deref().map(|path| (path, Evidence::Program));
    let working = working
        .as_deref()
        .map(|path| (path, Evidence::WorkingFolder));
    let subject: Vec<_> = program.into_iter().chain(working).collect();
    matches_on(dim, &subject, Some(&process.name))
}

fn mark_of_parent(
    dim: &CompiledDimension,
    process: &ProcessInfo,
    processes: &[ProcessInfo],
    family: &Family<'_>,
) -> Option<RuleMatch> {
    family.ancestors(process).find_map(|index| {
        let parent = &processes[index];
        let mut rules = matches_of(dim, parent).into_iter();
        let mut rule = rules.find(RuleMatch::decides)?;
        rule.found_by = Evidence::Parent {
            pid: parent.pid,
            name: parent.name.clone(),
        };
        Some(rule)
    })
}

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
    resolved: Resolved,
    pub marks: Arc<BTreeMap<String, String>>,
}

impl FolderMarks {
    fn new(classifier: &LensClassifier, resolved: Resolved) -> Rc<Self> {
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

pub(crate) fn visit_disk_atoms(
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

pub(crate) fn path_ancestors(path: &str) -> Vec<String> {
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
                    notes: BTreeMap::new(),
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
                    notes: BTreeMap::new(),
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
                    notes: BTreeMap::new(),
                },
            ],
            views: vec![],
        };

        let clf = LensClassifier::compile(&config, Resource::Disk, &HostId::LOCAL).unwrap();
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
            notes: BTreeMap::new(),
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
        let clf = LensClassifier::compile(&config, Resource::Memory, &HostId::LOCAL).unwrap();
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
                notes: BTreeMap::new(),
            }],
            views: vec![],
        };
        let clf = LensClassifier::compile(&config, Resource::Disk, &HostId::LOCAL).unwrap();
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
                    notes: BTreeMap::new(),
                },
                DimensionDef {
                    dimension: "Project".into(),
                    policy: DimensionPolicy::default(),
                    marks: BTreeMap::new(),
                    each: vec!["~/repos/*".into()],
                    derive: None,
                    notes: BTreeMap::new(),
                },
            ],
            views: vec![],
        };
        let clf = LensClassifier::compile(&config, Resource::Cpu, &HostId::LOCAL).unwrap();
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
            network: None,
        };
        let marks = clf.classify_process(&proc);
        assert_eq!(marks.get("Tool").map(String::as_str), Some("Rust"));
        assert_eq!(marks.get("Project").map(String::as_str), Some("heft"));
    }
}

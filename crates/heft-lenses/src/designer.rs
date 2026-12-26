use crate::{
    LensEngine, LensRoute,
    classifier::{DiskAtom, extract_disk_atoms},
    passes,
    rules::applicable_dimensions,
};
use anyhow::{Result, ensure};
use heft_core::tree::DiskTree;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Level {
    Lens(String),
    Location,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub by: Level,
    pub value: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Branch {
    pub under: Vec<Step>,
    pub levels: Vec<Level>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Design {
    pub scope: String,
    #[serde(default)]
    pub filters: BTreeMap<String, Option<String>>,
    pub levels: Vec<Level>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<Branch>,
}

impl Design {
    pub fn continuation(&self, path: &[Step]) -> &[Level] {
        let mut levels = self.levels.as_slice();
        for (i, _) in path.iter().enumerate() {
            levels = self
                .branches
                .iter()
                .find(|b| b.under == path[..=i])
                .map_or_else(
                    || levels.get(1..).unwrap_or_default(),
                    |b| b.levels.as_slice(),
                );
        }
        levels
    }

    pub fn set_branch(&mut self, under: Vec<Step>, levels: Option<Vec<Level>>) {
        self.branches.retain(|b| b.under != under);
        if let Some(levels) = levels {
            self.branches.push(Branch { under, levels });
        }
    }

    pub fn from_route(scope: String, route: LensRoute) -> Self {
        Self {
            scope,
            branches: Vec::new(),
            filters: route.filters,
            levels: route.arrange.into_iter().map(Level::Lens).collect(),
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Amount {
    pub bytes: u64,
    pub items: u64,
}
impl Amount {
    fn add(&mut self, atom: &DiskAtom) {
        self.bytes += atom.bytes;
        self.items += atom.count;
    }
}

#[derive(Default, Debug)]
pub struct Coverage {
    pub untested: Amount,
    pub untested_ids: Vec<usize>,
    pub matched: Amount,
    pub overlap: Amount,
    pub single: Amount,
    pub single_ids: Vec<usize>,
    pub unmatched: Amount,
    pub unmatched_ids: Vec<usize>,
    pub overlap_ids: Vec<usize>,
}

#[derive(Default, Debug)]
pub struct Breakdown {
    pub marked: Option<Amount>,
    pub parents: usize,
    pub split: usize,
    pub groups: usize,
}

#[derive(Debug)]
pub struct Group {
    pub next: Option<Level>,
    pub offset: u64,
    pub parent: usize,
    pub key: Option<String>,
    pub amount: Amount,
    pub members: Range<usize>,
    pub children: Range<usize>,
}

#[derive(Default, Debug)]
pub struct Report {
    pub active_branches: BTreeSet<usize>,
    pub scope: Amount,
    pub coverage: Option<Coverage>,
    pub levels: Vec<Breakdown>,
    pub groups: Vec<Group>,
    pub members: Vec<usize>,
    leaves: Vec<usize>,
}

impl Report {
    pub fn item_path(&self, item: usize) -> Vec<Step> {
        self.path(self.leaves[item])
    }

    pub fn path(&self, mut id: usize) -> Vec<Step> {
        let mut path = Vec::new();
        while id != 0 {
            let group = &self.groups[id];
            id = group.parent;
            path.push(Step {
                by: self.groups[id].next.clone().expect("grouping of parent"),
                value: group.key.clone(),
            });
        }
        path.reverse();
        path
    }
}

#[derive(Clone, Copy, Default)]
struct Route<'a> {
    levels: &'a [Level],
    depth: usize,
    hits: u8,
    tested: bool,
}

impl Coverage {
    fn record(&mut self, id: usize, atom: &DiskAtom, route: Route<'_>) {
        if route.hits > 0 {
            self.matched.add(atom);
        }
        match route.hits {
            _ if !route.tested => {
                self.untested.add(atom);
                self.untested_ids.push(id);
            }
            0 => {
                self.unmatched.add(atom);
                self.unmatched_ids.push(id);
            }
            1 => {
                self.single.add(atom);
                self.single_ids.push(id);
            }
            _ => {
                self.overlap.add(atom);
                self.overlap_ids.push(id);
            }
        }
    }
}

pub struct DiskIndex {
    tree: Arc<DiskTree>,
    atoms: Vec<DiskAtom>,
    pub choices: BTreeMap<String, BTreeSet<String>>,
}

impl DiskIndex {
    pub fn new(tree: Arc<DiskTree>, engine: &LensEngine) -> Self {
        let atoms = extract_disk_atoms(&tree, tree.root, &engine.disk);
        let mut choices: BTreeMap<String, BTreeSet<String>> =
            applicable_dimensions(&engine.config.dimensions, heft_core::Resource::Disk)
                .into_iter()
                .map(|d| {
                    (
                        d.dimension.clone(),
                        d.known_marks().into_iter().map(str::to_owned).collect(),
                    )
                })
                .collect();
        for atom in &atoms {
            for (dim, mark) in atom.marks.iter() {
                let marks = choices.get_mut(dim).expect("compiled disk dimension");
                if !marks.contains(mark) {
                    marks.insert(mark.clone());
                }
            }
        }
        Self {
            tree,
            atoms,
            choices,
        }
    }

    pub fn tree(&self) -> &DiskTree {
        &self.tree
    }

    pub fn validate(&self, design: &Design) -> Result<()> {
        ensure!(
            !design.scope.is_empty() && self.tree.find_by_path(&design.scope).is_some(),
            "Scope is absent from this scan"
        );
        let mut paths = std::collections::HashSet::new();
        let validate = |levels: &[Level], path: &[Step]| -> Result<()> {
            let mut seen = BTreeSet::new();
            for by in path.iter().map(|step| &step.by).chain(levels) {
                if let Level::Lens(dim) = by {
                    ensure!(
                        self.choices.contains_key(dim),
                        "Unavailable disk lens: {dim}"
                    );
                    ensure!(seen.insert(dim), "Repeated lens: {dim}");
                }
            }
            Ok(())
        };
        validate(&design.levels, &[])?;
        for branch in &design.branches {
            ensure!(!branch.under.is_empty(), "A branch needs a parent");
            ensure!(paths.insert(&branch.under), "Duplicate branch");
            validate(&branch.levels, &branch.under)?;
        }
        for dim in design.filters.keys() {
            ensure!(
                self.choices.contains_key(dim),
                "Unavailable disk lens: {dim}"
            );
        }
        Ok(())
    }

    pub fn evaluate(&self, design: &Design) -> Result<Report> {
        self.validate(design)?;
        let mut rules = std::collections::HashMap::new();
        for (i, b) in design.branches.iter().enumerate() {
            rules
                .entry(b.under.len())
                .or_insert_with(std::collections::HashMap::new)
                .insert(b.under.as_slice(), (i, b.levels.as_slice()));
        }
        let mut report = Report {
            leaves: vec![0; self.atoms.len()],
            ..Default::default()
        };
        let mut selected = Amount::default();
        let scope = Path::new(&design.scope);
        for (id, atom) in self.atoms.iter().enumerate() {
            if !Path::new(&atom.path).starts_with(scope) {
                continue;
            }
            report.scope.add(atom);
            if !passes(&design.filters, &atom.marks) {
                continue;
            }
            selected.add(atom);
            report.members.push(id);
        }
        report.groups.push(Group {
            next: None,
            offset: 0,
            parent: 0,
            key: None,
            amount: selected,
            members: 0..report.members.len(),
            children: 0..0,
        });
        let mut routes = vec![Route {
            levels: &design.levels,
            ..Default::default()
        }];
        let mut first_parent = 0;
        while !routes.is_empty() {
            let mut stats = Breakdown::default();
            let mut more = Vec::new();
            let first = report.groups.len();
            let mut has_level = false;
            for (offset, route) in routes.into_iter().enumerate() {
                let parent = first_parent + offset;
                let range = report.groups[parent].members.clone();
                let cursor = report.groups.len();
                report.groups[parent].children = cursor..cursor;
                let Some((level, rest)) = route.levels.split_first() else {
                    for &id in &report.members[range] {
                        report.leaves[id] = parent;
                        report
                            .coverage
                            .get_or_insert_default()
                            .record(id, &self.atoms[id], route);
                    }
                    continue;
                };
                has_level = true;
                report.groups[parent].next = Some(level.clone());
                if matches!(level, Level::Lens(_)) {
                    stats.marked.get_or_insert_default();
                }
                if range.is_empty() {
                    continue;
                }
                stats.parents += 1;
                let mut buckets: BTreeMap<Option<&str>, Vec<usize>> = BTreeMap::new();
                for &i in &report.members[range.clone()] {
                    let atom = &self.atoms[i];
                    let key = match level {
                        Level::Lens(dim) => atom.marks.get(dim).map(String::as_str),
                        Level::Location => Path::new(&atom.path)
                            .strip_prefix(scope)?
                            .iter()
                            .nth(route.depth)
                            .and_then(|s| s.to_str()),
                    };
                    if matches!(level, Level::Lens(_))
                        && key.is_some()
                        && let Some(marked) = &mut stats.marked
                    {
                        marked.add(atom);
                    }
                    buckets.entry(key).or_default().push(i);
                }
                stats.split += usize::from(buckets.len() > 1);
                stats.groups += buckets.len();
                let start = report.groups.len();
                let mut cursor = range.start;
                for (key, ids) in buckets {
                    let mut amount = Amount::default();
                    for &id in &ids {
                        amount.add(&self.atoms[id]);
                    }
                    let members = cursor..cursor + ids.len();
                    report.members[members.clone()].copy_from_slice(&ids);
                    cursor = members.end;
                    report.groups.push(Group {
                        next: None,
                        offset: 0,
                        parent,
                        key: key.map(String::from),
                        amount,
                        members,
                        children: 0..0,
                    });
                }
                report.groups[start..]
                    .sort_by_key(|g| (g.key.is_none(), std::cmp::Reverse(g.amount.bytes)));
                report.groups[parent].children = start..report.groups.len();
                let mut offset = report.groups[parent].offset;
                for id in report.groups[parent].children.clone() {
                    let mut levels = rest;
                    if let Some(at_depth) = rules.get(&(report.levels.len() + 1))
                        && let Some(&(i, custom)) = at_depth.get(report.path(id).as_slice())
                    {
                        report.active_branches.insert(i);
                        levels = custom;
                    }
                    let g = &mut report.groups[id];
                    g.offset = offset;
                    offset += g.amount.bytes;
                    let lens = matches!(level, Level::Lens(_));
                    more.push(Route {
                        levels,
                        depth: route.depth + usize::from(!lens),
                        hits: route.hits.saturating_add(u8::from(lens && g.key.is_some())),
                        tested: route.tested || lens,
                    });
                }
            }
            first_parent = first;
            routes = more;
            if has_level {
                report.levels.push(stats);
            }
        }
        if selected.bytes == 0 {
            report.levels = design
                .levels
                .iter()
                .map(|level| Breakdown {
                    marked: matches!(level, Level::Lens(_)).then(Amount::default),
                    ..Default::default()
                })
                .collect();
        }
        if report.levels.iter().all(|l| l.marked.is_none()) {
            report.coverage = None;
        } else {
            report.coverage.get_or_insert_default();
        }
        Ok(report)
    }

    pub fn item(&self, id: usize) -> &DiskAtom {
        &self.atoms[id]
    }
}

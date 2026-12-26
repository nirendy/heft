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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Level {
    Lens(String),
    Location,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Design {
    pub scope: String,
    pub filters: BTreeMap<String, Option<String>>,
    pub levels: Vec<Level>,
}

impl Design {
    pub fn from_route(scope: String, route: LensRoute) -> Self {
        Self {
            scope,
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
    pub parent: usize,
    pub key: Option<String>,
    pub amount: Amount,
    pub members: Range<usize>,
    pub children: Range<usize>,
}

#[derive(Default, Debug)]
pub struct Report {
    pub scope: Amount,
    pub coverage: Option<Coverage>,
    pub levels: Vec<Breakdown>,
    pub groups: Vec<Group>,
    pub members: Vec<usize>,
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

    pub fn evaluate(&self, design: &Design) -> Result<Report> {
        ensure!(
            !design.scope.is_empty() && self.tree.find_by_path(&design.scope).is_some(),
            "Scope is absent from this scan"
        );
        let mut lenses = BTreeSet::new();
        for level in &design.levels {
            if let Level::Lens(dim) = level {
                ensure!(lenses.insert(dim), "Repeated lens: {dim}");
            }
        }
        for dim in lenses.iter().copied().chain(design.filters.keys()) {
            ensure!(
                self.choices.contains_key(dim),
                "Unavailable disk lens: {dim}"
            );
        }
        let mut report = Report::default();
        if !lenses.is_empty() {
            report.coverage = Some(Coverage::default());
        }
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
            if let Some(c) = &mut report.coverage {
                let hits = lenses
                    .iter()
                    .filter(|dim| atom.marks.contains_key(**dim))
                    .take(2)
                    .count();
                if hits == 0 {
                    c.unmatched.add(atom);
                    c.unmatched_ids.push(id);
                } else {
                    c.matched.add(atom);
                }
                if hits == 1 {
                    c.single.add(atom);
                    c.single_ids.push(id);
                }
                if hits == 2 {
                    c.overlap.add(atom);
                    c.overlap_ids.push(id);
                }
            }
        }
        report.groups.push(Group {
            parent: 0,
            key: None,
            amount: selected,
            members: 0..report.members.len(),
            children: 0..0,
        });
        let mut parents = 0..1;
        let mut depth = 0;
        for level in &design.levels {
            let mut stats = Breakdown::default();
            if matches!(level, Level::Lens(_)) {
                stats.marked = Some(Amount::default());
            }
            let first = report.groups.len();
            for parent in parents {
                let range = report.groups[parent].members.clone();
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
                            .nth(depth)
                            .and_then(|s| s.to_str()),
                    };
                    if key.is_some()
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
            }
            parents = first..report.groups.len();
            depth += usize::from(matches!(level, Level::Location));
            report.levels.push(stats);
        }
        Ok(report)
    }

    pub fn item(&self, id: usize) -> &DiskAtom {
        &self.atoms[id]
    }
}

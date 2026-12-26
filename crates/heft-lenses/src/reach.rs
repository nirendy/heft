use crate::classifier::{KnownPaths, LensClassifier, visit_disk_atoms};
use crate::types::{DimensionPolicy, LensConfig, MarkedPlace, RuleScope};
use crate::{DimensionDef, LensEngine};
use anyhow::{Context, Result};
use heft_core::Resource;
use heft_core::format::{expand_home, normalize_path};
use heft_core::resources::ProcessInfo;
use heft_core::tree::{DiskTree, NodeId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

const CORRECTED: &str = "\0corrected";

#[derive(Debug, Clone, Copy, Default)]
pub struct Seen<'a> {
    pub tree: Option<&'a DiskTree>,
    pub processes: &'a [ProcessInfo],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reach {
    pub dimension: String,
    pub pattern: String,
    pub followers: Vec<String>,
    pub resources: Vec<Resource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<FileReach>,
    pub processes: Vec<ProcessReach>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileReach {
    pub bytes: u64,
    pub count: u64,
    pub kept_bytes: u64,
    pub kept_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessReach {
    pub pid: u32,
    pub name: String,
    pub mark: Option<String>,
}

pub fn process_rule(process: &ProcessInfo) -> String {
    let Some(exe) = process.exe.as_deref() else {
        return process.name.clone();
    };
    match exe.find(".app/") {
        Some(end) => exe[..end + ".app".len()].to_owned(),
        None => exe.to_owned(),
    }
}

struct Alone {
    now: LensClassifier,
    then: LensClassifier,
}

impl Alone {
    fn new(
        engine: &LensEngine,
        dim: &DimensionDef,
        edit: impl Fn(&mut DimensionDef),
    ) -> Result<Self> {
        let plain = DimensionDef {
            policy: DimensionPolicy {
                from_parent: dim.policy.from_parent,
                ..DimensionPolicy::default()
            },
            derive: None,
            notes: BTreeMap::new(),
            ..dim.clone()
        };
        let mut edited = plain.clone();
        edit(&mut edited);
        let compile = |dim| {
            let alone = LensConfig {
                dimensions: vec![dim],
                views: Vec::new(),
                covers: Default::default(),
                home: engine.config().home.clone(),
            };
            LensClassifier::compile(&alone, Resource::Disk, engine.host())
        };
        Ok(Self {
            now: compile(plain)?,
            then: compile(edited)?,
        })
    }

    fn processes(
        &self,
        name: &str,
        processes: &[ProcessInfo],
        is_changed: impl Fn(Option<&String>, Option<&String>) -> bool,
        shown: impl Fn(Option<&String>, Option<&String>) -> Option<String>,
    ) -> Vec<ProcessReach> {
        let marks =
            |lens: &LensClassifier| lens.classify_processes(processes, &mut KnownPaths::default());
        let changes = marks(&self.now).into_iter().zip(marks(&self.then));
        let found = processes.iter().zip(changes).filter_map(|(process, both)| {
            let (now, then) = (both.0.get(name), both.1.get(name));
            is_changed(now, then).then(|| ProcessReach {
                pid: process.pid,
                name: process.name.clone(),
                mark: shown(now, then),
            })
        });
        found.collect()
    }

    fn files(&self, name: &str, tree: &DiskTree, folder: NodeId) -> FileReach {
        let mut reach = FileReach::default();
        let inside = |marks: &BTreeMap<String, String>| {
            marks.get(name).is_some_and(|mark| mark == CORRECTED)
        };
        visit_disk_atoms(tree, folder, &self.then, |atom| {
            let (bytes, count) = if inside(&atom.marks) {
                (&mut reach.bytes, &mut reach.count)
            } else {
                (&mut reach.kept_bytes, &mut reach.kept_count)
            };
            *bytes += atom.bytes;
            *count += atom.count;
        });
        reach
    }
}

impl LensEngine {
    pub fn place<'a>(&'a self, pattern: &'a str) -> MarkedPlace<'a> {
        MarkedPlace {
            pattern,
            host: self.host(),
            home: &self.config().home,
        }
    }

    pub fn reach(
        &self,
        dimension: &str,
        place: &MarkedPlace<'_>,
        scope: RuleScope,
        seen: Seen<'_>,
    ) -> Result<Reach> {
        let config = self.config();
        let dim = config.dimension(dimension).context("unknown dimension")?;
        let pattern = place.pattern;
        let alone = Alone::new(self, dim, |dim| dim.set_place(place, scope, CORRECTED))?;
        let resources: Vec<Resource> = Resource::ALL
            .into_iter()
            .filter(|&resource| dim.applies_to(resource))
            .collect();
        let name = dim.dimension.as_str();
        let corrected = |mark: Option<&String>| mark.is_some_and(|mark| mark == CORRECTED);
        let of_processes = resources.iter().any(|&resource| resource != Resource::Disk);
        let processes = if of_processes {
            let is_changed = |_: Option<&String>, then: Option<&String>| corrected(then);
            alone.processes(name, seen.processes, is_changed, |now, _| now.cloned())
        } else {
            Vec::new()
        };
        let tree = seen.tree.filter(|_| dim.applies_to(Resource::Disk));
        let files = tree.and_then(|tree| {
            let folder = covered(tree, &expand_home(pattern, &config.home))?;
            Some(alone.files(name, tree, folder))
        });
        Ok(Reach {
            dimension: name.to_owned(),
            pattern: pattern.to_owned(),
            followers: config.followers(name),
            resources,
            only_on: (scope == RuleScope::ThisHost).then(|| self.host().name().to_owned()),
            files,
            processes,
        })
    }

    pub fn marks_from_parents(
        &self,
        dimension: &str,
        processes: &[ProcessInfo],
    ) -> Result<Vec<ProcessReach>> {
        let dim = self.config().dimension(dimension);
        let dim = dim.context("unknown dimension")?;
        let alone = Alone::new(self, dim, |dim| {
            dim.policy.from_parent = !dim.policy.from_parent;
        })?;
        let is_changed = |now: Option<&String>, then: Option<&String>| now != then;
        Ok(
            alone.processes(&dim.dimension, processes, is_changed, |now, then| {
                then.or(now).cloned()
            }),
        )
    }
}

fn covered(tree: &DiskTree, place: &str) -> Option<NodeId> {
    let place = normalize_path(place);
    if !place.starts_with('/') || Path::new(&tree.root_path).starts_with(&place) {
        return Some(tree.root);
    }
    tree.find_by_path(&place)
}

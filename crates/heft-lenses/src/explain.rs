use crate::rules::{CompiledDimension, RuleHit, RuleKind, RuleSet};
use heft_core::resources::ProcessInfo;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleMatch {
    pub mark: String,
    pub rule: String,
    pub at: String,
    pub kind: RuleKind,
    pub found_by: Clue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed_over: Option<PassedOver>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip)]
    pub(crate) path: Option<String>,
    #[serde(skip)]
    host: Option<String>,
    #[serde(skip)]
    length: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Clue {
    Path,
    Program,
    WorkingFolder,
    ProcessName,
    Parent { pid: u32, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PassedOver {
    OtherHost { host: String },
    FollowsLens { lens: String },
    LaterClue,
    FartherFolder,
    BroaderKind,
    EveryHost,
    ShorterPattern,
    LaterInOrder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParentMark {
    pub mark: String,
    pub pid: u32,
    pub name: String,
}

impl RuleMatch {
    pub(crate) fn new(hit: &RuleHit, at: &str, found_by: Clue) -> Self {
        Self {
            mark: hit.mark.clone(),
            rule: hit.rule.clone(),
            at: at.to_owned(),
            kind: hit.kind,
            found_by,
            passed_over: None,
            note: None,
            path: None,
            host: hit.host.clone(),
            length: hit.length,
        }
    }

    pub fn decides(&self) -> bool {
        self.passed_over.is_none()
    }

    fn passed_over_for(&self, winner: &Self) -> PassedOver {
        if self.found_by != winner.found_by {
            PassedOver::LaterClue
        } else if self.at != winner.at {
            PassedOver::FartherFolder
        } else if self.kind != winner.kind {
            PassedOver::BroaderKind
        } else if self.host != winner.host {
            PassedOver::EveryHost
        } else if self.length != winner.length {
            PassedOver::ShorterPattern
        } else {
            PassedOver::LaterInOrder
        }
    }
}

fn along(set: &RuleSet, path: &str, found_by: &Clue) -> Vec<RuleMatch> {
    let ancestors = crate::classifier::path_ancestors(path);
    let mut found = Vec::new();
    for at in ancestors.iter().rev() {
        set.for_each_hit(at, |hit| {
            found.push(RuleMatch {
                path: Some(path.to_owned()),
                ..RuleMatch::new(&hit, at, found_by.clone())
            });
        });
    }
    found
}

pub(crate) fn matches_on(
    dim: &CompiledDimension,
    subject: &[(&str, Clue)],
    process_name: Option<&str>,
) -> Vec<RuleMatch> {
    let search = |set: &RuleSet| {
        let mut found: Vec<RuleMatch> = subject
            .iter()
            .flat_map(|(path, found_by)| along(set, path, found_by))
            .collect();
        if let Some(name) = process_name {
            let named = set.named(name);
            found.extend(named.map(|hit| RuleMatch::new(hit, name, Clue::ProcessName)));
        }
        let mut seen = HashSet::new();
        found.retain(|rule| seen.insert((rule.mark.clone(), rule.rule.clone())));
        found
    };
    let mut found = search(&dim.rules);
    if let Some((winner, others)) = found.split_first_mut() {
        for other in others {
            other.passed_over = Some(other.passed_over_for(winner));
        }
    }
    for (host, set) in &dim.elsewhere {
        found.extend(search(set).into_iter().take(1).map(|rule| RuleMatch {
            passed_over: Some(PassedOver::OtherHost { host: host.clone() }),
            ..rule
        }));
    }
    found
}

pub(crate) struct Family<'a> {
    processes: &'a [ProcessInfo],
    by_pid: HashMap<u32, usize>,
}

impl<'a> Family<'a> {
    pub(crate) fn new(processes: &'a [ProcessInfo]) -> Self {
        let pids = processes.iter().enumerate();
        Self {
            processes,
            by_pid: pids.map(|(index, process)| (process.pid, index)).collect(),
        }
    }

    pub(crate) fn ancestors(&self, process: &ProcessInfo) -> impl Iterator<Item = usize> {
        let parent = |child: &ProcessInfo| {
            let index = *self.by_pid.get(&child.ppid?)?;
            let parent = &self.processes[index];
            let reused_pid = parent
                .start_time
                .zip(child.start_time)
                .is_some_and(|(parent, child)| parent > child);
            (parent.pid != child.pid && !reused_pid).then_some(index)
        };
        std::iter::successors(parent(process), move |&index| {
            parent(&self.processes[index])
        })
        .take(self.processes.len())
    }
}

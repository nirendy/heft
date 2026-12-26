use crate::explain::{ParentMark, RuleMatch};
use crate::rules::{expand_braces, split_host};
use anyhow::{Context, Result};
use heft_core::format::{collapse_home, expand_home};
use heft_core::{HostId, Resource};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DimensionPolicy {
    #[serde(default)]
    pub question: String,
    #[serde(default = "default_resources")]
    pub resources: Vec<Resource>,
    #[serde(default)]
    pub manual: bool,
    #[serde(default)]
    pub highlight_mark: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_parent: bool,
}

fn default_resources() -> Vec<Resource> {
    Resource::ALL.to_vec()
}

impl Default for DimensionPolicy {
    fn default() -> Self {
        Self {
            question: String::new(),
            resources: default_resources(),
            manual: false,
            highlight_mark: None,
            from_parent: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeriveRule {
    pub from: String,
    #[serde(default)]
    pub map: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DimensionDef {
    pub dimension: String,
    #[serde(default)]
    pub policy: DimensionPolicy,
    #[serde(default)]
    pub marks: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub each: Vec<String>,
    #[serde(default)]
    pub derive: Option<DeriveRule>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleScope {
    EveryHost,
    ThisHost,
}

#[derive(Debug, Clone, Copy)]
pub struct MarkedPlace<'a> {
    pub pattern: &'a str,
    pub host: &'a HostId,
    pub home: &'a str,
}

impl MarkedPlace<'_> {
    pub(crate) fn rule(&self, scope: RuleScope) -> String {
        let pattern = collapse_home(&expand_home(self.pattern, self.home), self.home);
        match scope {
            RuleScope::EveryHost => pattern,
            RuleScope::ThisHost => format!("{}:{pattern}", self.host.name()),
        }
    }

    pub(crate) fn scope_of(&self, rule: &str) -> Option<RuleScope> {
        let (host, pattern) = split_host(rule);
        let pattern = pattern.strip_suffix("/**").unwrap_or(pattern);
        if expand_home(pattern, self.home) != expand_home(self.pattern, self.home) {
            return None;
        }
        match host {
            None => Some(RuleScope::EveryHost),
            Some(name) => (name == self.host.name()).then_some(RuleScope::ThisHost),
        }
    }
}

impl DimensionDef {
    pub fn mark_scope(&self, place: &MarkedPlace<'_>) -> Option<RuleScope> {
        let rules = self.marks.values().flatten();
        let parts = rules.flat_map(|rule| expand_braces(rule));
        let mut scopes: Vec<RuleScope> = parts.filter_map(|part| place.scope_of(&part)).collect();
        scopes.sort_by_key(|scope| *scope == RuleScope::EveryHost);
        scopes.first().copied()
    }

    pub(crate) fn rules_without(
        rule: String,
        place: &MarkedPlace<'_>,
        scope: RuleScope,
    ) -> Vec<String> {
        let mut parts = expand_braces(&rule);
        let before = parts.len();
        parts.retain(|part| match place.scope_of(part) {
            Some(RuleScope::ThisHost) => false,
            Some(RuleScope::EveryHost) => scope == RuleScope::ThisHost,
            None => true,
        });
        if parts.len() == before {
            vec![rule]
        } else {
            parts
        }
    }

    pub fn clear_place(&mut self, place: &MarkedPlace<'_>, scope: RuleScope) {
        for rules in self.marks.values_mut() {
            *rules = std::mem::take(rules)
                .into_iter()
                .flat_map(|rule| Self::rules_without(rule, place, scope))
                .collect();
        }
    }

    pub fn set_place(&mut self, place: &MarkedPlace<'_>, scope: RuleScope, mark: &str) {
        self.clear_place(place, scope);
        let marked = self.marks.entry(mark.to_owned()).or_default();
        marked.push(place.rule(scope));
    }

    pub fn applies_to(&self, resource: Resource) -> bool {
        self.policy.resources.is_empty() || self.policy.resources.contains(&resource)
    }

    pub fn known_marks(&self) -> BTreeSet<&str> {
        let derived = self.derive.iter().flat_map(|rule| rule.map.values());
        self.marks
            .keys()
            .chain(derived)
            .map(String::as_str)
            .collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LensRoute {
    #[serde(default)]
    pub arrange: Vec<String>,
    #[serde(default)]
    pub filters: BTreeMap<String, Option<String>>,
}

impl LensRoute {
    pub fn is_empty(&self) -> bool {
        self.arrange.is_empty() && self.filters.is_empty()
    }

    pub fn next_groups(&self) -> impl Iterator<Item = &String> {
        let open = |dimension: &&String| !self.filters.contains_key(*dimension);
        self.arrange.iter().filter(open)
    }

    pub fn narrow(&mut self, dimension: &str, mark: Option<&str>) {
        let mark = mark.map(str::to_owned);
        self.filters.insert(dimension.to_owned(), mark);
    }

    pub fn toggle(&mut self, dimension: &str, mark: Option<&str>) {
        if self.filters.get(dimension).map(Option::as_deref) == Some(mark) {
            self.filters.remove(dimension);
        } else {
            self.narrow(dimension, mark);
        }
    }

    pub fn still_to_group(&self) -> Self {
        Self {
            arrange: self.next_groups().cloned().collect(),
            filters: self.filters.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensViewDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub resource: Resource,
    pub route: LensRoute,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensConfig {
    #[serde(default)]
    pub covers: BTreeSet<Resource>,
    pub home: String,
    #[serde(default)]
    pub dimensions: Vec<DimensionDef>,
    #[serde(default)]
    pub views: Vec<LensViewDef>,
}

impl LensConfig {
    pub(crate) fn cover_new_resources(&mut self) -> bool {
        let written_before_network = !self.covers.contains(&Resource::Network);
        if written_before_network {
            for dim in &mut self.dimensions {
                let resources = &mut dim.policy.resources;
                let sorts_processes =
                    resources.contains(&Resource::Cpu) || resources.contains(&Resource::Memory);
                if sorts_processes && !resources.contains(&Resource::Network) {
                    resources.push(Resource::Network);
                }
            }
            self.covers = Resource::ALL.into();
        }
        written_before_network
    }

    pub fn dimension(&self, name: &str) -> Option<&DimensionDef> {
        let named = |same: fn(&str, &str) -> bool| {
            self.dimensions.iter().find(|d| same(&d.dimension, name))
        };
        named(|a, b| a == b).or_else(|| named(str::eq_ignore_ascii_case))
    }

    pub fn dimension_mut(&mut self, name: &str) -> Result<&mut DimensionDef> {
        let mut dimensions = self.dimensions.iter_mut();
        dimensions
            .find(|dim| dim.dimension == name)
            .with_context(|| format!("unknown dimension {name}"))
    }

    pub fn followers(&self, name: &str) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        let mut pending = vec![name];
        while let Some(source) = pending.pop() {
            for dim in &self.dimensions {
                let follows = dim.derive.as_ref().is_some_and(|rule| rule.from == source);
                if follows && dim.dimension != name && !found.contains(&dim.dimension) {
                    found.push(dim.dimension.clone());
                    pending.push(&dim.dimension);
                }
            }
        }
        found
    }

    pub fn dimensions_for(&self, resource: Resource) -> impl Iterator<Item = &DimensionDef> {
        let applies = move |dim: &&DimensionDef| dim.applies_to(resource);
        self.dimensions.iter().filter(applies)
    }

    pub fn collections(&self, host: &HostId) -> Vec<String> {
        let mut folders: Vec<String> = self
            .dimensions_for(Resource::Disk)
            .flat_map(|dim| &dim.each)
            .flat_map(|rule| expand_braces(rule))
            .filter_map(|rule| {
                let (only_on, folder) = split_host(&rule);
                let applies = only_on.is_none_or(|name| name == host.name());
                let folder = folder.strip_suffix("/*").filter(|_| applies)?;
                Some(expand_home(folder, &self.home))
            })
            .filter(|folder| !folder.contains(['*', '?', '[']))
            .collect();
        folders.sort();
        folders.dedup();
        folders
    }

    pub fn keep_applicable(&self, route: &mut LensRoute, resource: Resource) {
        let applies = |name: &String| self.dimensions_for(resource).any(|d| d.dimension == *name);
        route.arrange.retain(applies);
        route.filters.retain(|name, _| applies(name));
    }

    pub fn view(&self, name: &str) -> Option<&LensViewDef> {
        let wanted = plain_words(name);
        self.views.iter().find(|v| plain_words(&v.name) == wanted)
    }
}

fn plain_words(name: &str) -> Vec<String> {
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensExplainRow {
    pub dimension: String,
    pub mark: Option<String>,
    pub rule: Option<String>,
    pub set_at: Option<String>,
    pub derived_from: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub note_at: Option<String>,
    #[serde(default)]
    pub rules: Vec<RuleMatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_mark: Option<ParentMark>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensConflict {
    pub dimension: String,
    pub path: String,
    pub marks: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensGap {
    pub path: String,
    pub bytes: u64,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DimensionCoverage {
    pub dimension: String,
    pub covered_bytes: u64,
    pub total_bytes: u64,
    pub mark_totals: Vec<(Option<String>, u64, u64)>,
    pub top_gaps: Vec<LensGap>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverageAudit {
    pub total_bytes: u64,
    pub any_marked_bytes: u64,
    pub dimensions: Vec<DimensionCoverage>,
    pub conflicts: Vec<LensConflict>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_that_hold_projects_and_apps_come_from_the_rules() {
        let mut lenses = crate::starter_config("/home/example");
        for dim in &mut lenses.dimensions {
            dim.each.clear();
        }
        let rules = [
            "~/work/*",
            "~/work/tools/*",
            "~/{a,b}/*",
            "~/x*/y/*",
            "box:~/far/*",
        ];
        lenses.dimensions[0].each = rules.map(String::from).to_vec();
        let found = lenses.collections(&HostId::LOCAL);
        let at = |name: &str| format!("/home/example/{name}");
        assert_eq!(found, ["a", "b", "work", "work/tools"].map(at));
    }

    #[test]
    fn clearing_one_path_keeps_the_rest_of_its_group() {
        let mut dim = DimensionDef {
            dimension: "Material".into(),
            policy: DimensionPolicy::default(),
            marks: BTreeMap::from([(
                "Caches".into(),
                vec!["~/{.cache,.npm}/**".into(), "~/tmp/**".into()],
            )]),
            each: vec![],
            derive: None,
            notes: BTreeMap::new(),
        };
        let at = |pattern| MarkedPlace {
            pattern,
            host: &HostId::LOCAL,
            home: "/Users/example",
        };
        dim.clear_place(&at("/Users/example/.npm"), RuleScope::EveryHost);
        assert_eq!(dim.mark_scope(&at("~/.npm")), None);
        let everywhere = Some(RuleScope::EveryHost);
        assert_eq!(dim.mark_scope(&at("/Users/example/.cache")), everywhere);
        assert_eq!(dim.marks["Caches"], ["~/.cache/**", "~/tmp/**"]);
        dim.clear_place(&at("/Users/example/other"), RuleScope::EveryHost);
        assert_eq!(dim.marks["Caches"].len(), 2);
    }

    #[test]
    fn a_mark_for_one_host_leaves_the_others_alone() {
        let mut dim: DimensionDef = serde_yaml_ng::from_str(
            "{dimension: Material, marks: {Caches: ['{box,lab}:~/data', ~/data]}}",
        )
        .unwrap();
        let host = HostId::ssh("box");
        let place = MarkedPlace {
            pattern: "~/data",
            host: &host,
            home: "/home/example",
        };
        dim.set_place(&place, RuleScope::ThisHost, "Documents");
        assert_eq!(dim.marks["Caches"], ["lab:~/data", "~/data"]);
        assert_eq!(dim.marks["Documents"], ["box:~/data"]);
        dim.set_place(&place, RuleScope::EveryHost, "Media");
        assert_eq!(dim.marks["Caches"], ["lab:~/data"]);
        assert!(dim.marks["Documents"].is_empty());
        assert_eq!(dim.marks["Media"], ["~/data"]);
    }

    #[test]
    fn a_lens_file_without_the_new_setting_is_written_back_unchanged() {
        let policy = DimensionPolicy::default();
        assert!(!policy.from_parent);
        let text = serde_yaml_ng::to_string(&policy).unwrap();
        assert!(!text.contains("from_parent"), "{text}");
    }
}

use crate::rules::{expand_braces, product_name};
use heft_core::Resource;
use heft_core::format::expand_home;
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
}

fn rule_names(rule: &str, path: &str, home: &str) -> bool {
    let whole = |rule: &str| rule.strip_suffix("/**").unwrap_or(rule).to_owned();
    whole(&expand_home(rule, home)) == whole(path)
}

impl DeriveRule {
    pub fn mark_for(&self, source: &str) -> Option<&String> {
        let product = product_name(source);
        self.map.get(source).or_else(|| {
            let mut known = self.map.iter();
            Some(known.find(|(name, _)| product_name(name) == product)?.1)
        })
    }
}

impl LensConfig {
    pub fn set_mark(
        &mut self,
        dimension: &str,
        mark: &str,
        paths: &[String],
        rules: &[String],
    ) -> bool {
        let home = self.home.clone();
        let mut dims = self.dimensions.iter_mut();
        let dim = dims.find(|dim| dim.dimension == dimension);
        let rules: BTreeSet<&str> = rules.iter().map(|rule| rule.trim()).collect();
        let Some(dim) = dim.filter(|_| !rules.contains("")) else {
            return false;
        };
        for path in paths
            .iter()
            .map(String::as_str)
            .chain(rules.iter().copied())
        {
            dim.clear_path(&expand_home(path, &home), &home);
        }
        let known = dim.marks.entry(mark.to_owned()).or_default();
        known.extend(rules.into_iter().map(str::to_owned));
        true
    }
}

impl DimensionDef {
    pub fn names_path(&self, path: &str, home: &str) -> bool {
        let mut rules = self.marks.values().flatten();
        rules.any(|rule| {
            let parts = expand_braces(rule);
            parts.iter().any(|part| rule_names(part, path, home))
        })
    }

    pub fn clear_path(&mut self, path: &str, home: &str) {
        let is_path = |rule: &str| rule_names(rule, path, home);
        for rules in self.marks.values_mut() {
            *rules = std::mem::take(rules)
                .into_iter()
                .flat_map(|rule| {
                    let mut parts = expand_braces(&rule);
                    if parts.iter().any(|part| is_path(part)) {
                        parts.retain(|part| !is_path(part));
                        parts
                    } else {
                        vec![rule]
                    }
                })
                .collect();
        }
    }

    pub fn follow(&mut self, source: &str, mark: Option<String>) {
        if let Some(derive) = &mut self.derive {
            let product = product_name(source);
            derive.map.retain(|known, _| product_name(known) != product);
            let mapped = mark.map(|mark| (source.to_owned(), mark));
            derive.map.extend(mapped);
        }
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

    pub fn dimensions_for(&self, resource: Resource) -> impl Iterator<Item = &DimensionDef> {
        let applies = move |dim: &&DimensionDef| dim.applies_to(resource);
        self.dimensions.iter().filter(applies)
    }

    pub fn collections(&self) -> Vec<String> {
        let mut folders: Vec<String> = self
            .dimensions_for(Resource::Disk)
            .flat_map(|dim| &dim.each)
            .flat_map(|rule| expand_braces(rule))
            .filter_map(|rule| Some(expand_home(rule.strip_suffix("/*")?, &self.home)))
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

    pub fn view_of(&self, resource: Resource, name: &str) -> Option<&LensViewDef> {
        let mut here = self.views.iter().filter(|v| v.resource == resource);
        here.find(|v| v.name == name)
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

impl CoverageAudit {
    pub fn dimension(&self, name: &str) -> Option<&DimensionCoverage> {
        self.dimensions.iter().find(|dim| dim.dimension == name)
    }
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
        let rules = ["~/work/*", "~/work/tools/*", "~/{a,b}/*", "~/x*/y/*"];
        lenses.dimensions[0].each = rules.map(String::from).to_vec();
        let found = lenses.collections();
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
        };
        dim.clear_path("/Users/example/.npm", "/Users/example");
        assert!(!dim.names_path("/Users/example/.npm", "/Users/example"));
        assert!(dim.names_path("/Users/example/.cache", "/Users/example"));
        assert_eq!(dim.marks["Caches"], ["~/.cache/**", "~/tmp/**"]);
        dim.clear_path("/Users/example/other", "/Users/example");
        assert_eq!(dim.marks["Caches"].len(), 2);
    }
}

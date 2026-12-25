use crate::rules::expand_braces;
use heft_core::format::expand_home;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Disk,
    Cpu,
    Memory,
}

impl ResourceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ResourceKind::Disk => "disk",
            ResourceKind::Cpu => "cpu",
            ResourceKind::Memory => "memory",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DimensionPolicy {
    #[serde(default)]
    pub question: String,
    #[serde(default = "default_resources")]
    pub resources: Vec<ResourceKind>,
    #[serde(default)]
    pub manual: bool,
    #[serde(default)]
    pub highlight_mark: Option<String>,
}

fn default_resources() -> Vec<ResourceKind> {
    vec![ResourceKind::Disk, ResourceKind::Cpu, ResourceKind::Memory]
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

impl DimensionDef {
    pub fn clear_path(&mut self, path: &str, home: &str) {
        let is_path =
            |rule: &str| expand_home(rule.strip_suffix("/**").unwrap_or(rule), home) == path;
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

    pub fn applies_to(&self, resource: ResourceKind) -> bool {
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensViewDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub resource: ResourceKind,
    pub route: LensRoute,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LensConfig {
    pub home: String,
    #[serde(default)]
    pub dimensions: Vec<DimensionDef>,
    #[serde(default)]
    pub views: Vec<LensViewDef>,
}

impl LensConfig {
    pub fn dimension(&self, name: &str) -> Option<&DimensionDef> {
        let named = |same: fn(&str, &str) -> bool| {
            self.dimensions.iter().find(|d| same(&d.dimension, name))
        };
        named(|a, b| a == b).or_else(|| named(str::eq_ignore_ascii_case))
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessMetric {
    Cpu,
    Memory,
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(dim.marks["Caches"], ["~/.cache/**", "~/tmp/**"]);
        dim.clear_path("/Users/example/other", "/Users/example");
        assert_eq!(dim.marks["Caches"].len(), 2);
    }
}

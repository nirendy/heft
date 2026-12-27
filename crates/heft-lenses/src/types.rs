use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LensFilter {
    One(Option<String>),
    AnyOf(Vec<Option<String>>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LensRoute {
    #[serde(default)]
    pub arrange: Vec<String>,
    #[serde(default)]
    pub filters: BTreeMap<String, LensFilter>,
}

impl LensRoute {
    pub(crate) fn matches(&self, marks: &BTreeMap<String, String>) -> bool {
        self.filters.iter().all(|(dimension, filter)| {
            let actual = marks.get(dimension).map(String::as_str);
            filter.values().any(|expected| match expected {
                Some("*") => actual.is_some(),
                _ => expected == actual,
            })
        })
    }
}

impl LensFilter {
    pub fn values(&self) -> impl ExactSizeIterator<Item = Option<&str>> {
        let values = match self {
            Self::One(mark) => std::slice::from_ref(mark),
            Self::AnyOf(marks) => marks.as_slice(),
        };
        values
            .iter()
            .map(|mark| mark.as_deref().filter(|&value| value != "-"))
    }

    pub(crate) fn resolved(&self) -> Option<&str> {
        let mut values = self.values();
        if values.len() != 1 {
            return None;
        }
        values.next().flatten().filter(|&value| value != "*")
    }
}

impl From<Option<String>> for LensFilter {
    fn from(mark: Option<String>) -> Self {
        Self::One(mark)
    }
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

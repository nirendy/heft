use crate::config::{PROJECT, TOOL, WORKSPACE};
use crate::{LensEngine, ResourceKind, classifier::extract_disk_atoms};
use heft_core::{resources::ProcessInfo, tree::DiskTree};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub enum UsageScope<'a> {
    DiskCpu(&'a DiskTree),
    DiskMemory(&'a DiskTree),
    DiskAndProcesses(&'a DiskTree),
    Processes,
}

#[derive(Debug)]
pub enum UsageError {
    EmptyRoute,
    Duplicate(String),
    Unsupported(String, ResourceKind),
}

#[derive(Serialize)]
pub struct UsageReport {
    pub processes: usize,
    pub cpu_pct: Option<Coverage<f64>>,
    pub memory_bytes: Option<Coverage<u64>>,
    pub groups: Vec<UsageGroup>,
}

#[derive(Default, Serialize)]
pub struct Coverage<T> {
    pub classified: T,
    pub total: T,
    pub classified_processes: usize,
    pub positive_processes: usize,
    pub classified_positive_processes: usize,
    pub attribution: Option<Attribution<T>>,
}

#[derive(Default, Serialize)]
pub struct Attribution<T> {
    pub tool: T,
    pub project: T,
    pub workspace: T,
    pub tool_or_project: T,
    pub workspace_only: T,
    pub fallback_only: T,
    pub unclassified: T,
    pub attributed_processes: usize,
    pub attributed_positive_processes: usize,
}

#[derive(Default, Serialize)]
pub struct UsageGroup {
    pub marks: Vec<Option<String>>,
    pub disk_bytes: u64,
    pub cpu_pct: f64,
    pub memory_bytes: u64,
}

impl LensEngine {
    pub fn group_usage(
        &self,
        scope: UsageScope<'_>,
        processes: &[ProcessInfo],
        dimensions: &[String],
    ) -> Result<UsageReport, UsageError> {
        self.validate_usage(scope, dimensions)?;
        let key = |marks: &BTreeMap<String, String>| {
            dimensions
                .iter()
                .map(|name| marks.get(name).cloned())
                .collect::<Vec<_>>()
        };
        let mut groups = BTreeMap::<_, UsageGroup>::new();
        if let Some(tree) = scope.disk() {
            for atom in extract_disk_atoms(tree, &self.disk) {
                groups.entry(key(&atom.marks)).or_default().disk_bytes += atom.bytes;
            }
        }
        let detailed = dimensions.len() == 3
            && [TOOL, PROJECT, WORKSPACE]
                .iter()
                .all(|name| dimensions.iter().any(|d| d == name));
        let mut cpu_pct = scope.cpu().then(|| Coverage::new(detailed));
        let mut memory_bytes = scope.memory().then(|| Coverage::new(detailed));
        for process in processes {
            if let Some(cpu) = &mut cpu_pct {
                let marks = self.cpu.classify_process(process);
                let weight = if process.cpu_pct.is_finite() {
                    f64::from(process.cpu_pct.max(0.0))
                } else {
                    0.0
                };
                let route = key(&marks);
                if cpu.observe(&marks, &route, weight) {
                    groups.entry(route).or_default().cpu_pct += weight;
                }
            }
            if let Some(memory) = &mut memory_bytes {
                let marks = self.memory.classify_process(process);
                let weight = process.effective_memory_bytes();
                let route = key(&marks);
                if memory.observe(&marks, &route, weight) {
                    groups.entry(route).or_default().memory_bytes += weight;
                }
            }
        }
        let mut groups: Vec<_> = groups
            .into_iter()
            .map(|(marks, values)| UsageGroup { marks, ..values })
            .collect();
        groups.sort_by(|a, b| {
            b.disk_bytes
                .cmp(&a.disk_bytes)
                .then_with(|| b.cpu_pct.total_cmp(&a.cpu_pct))
                .then_with(|| b.memory_bytes.cmp(&a.memory_bytes))
        });
        Ok(UsageReport {
            processes: processes.len(),
            cpu_pct,
            memory_bytes,
            groups,
        })
    }

    fn validate_usage(
        &self,
        scope: UsageScope<'_>,
        dimensions: &[String],
    ) -> Result<(), UsageError> {
        if dimensions.is_empty() {
            return Err(UsageError::EmptyRoute);
        }
        for (index, name) in dimensions.iter().enumerate() {
            if dimensions[..index].contains(name) {
                return Err(UsageError::Duplicate(name.clone()));
            }
            for (enabled, resource, classifier) in [
                (scope.disk().is_some(), ResourceKind::Disk, &self.disk),
                (scope.cpu(), ResourceKind::Cpu, &self.cpu),
                (scope.memory(), ResourceKind::Memory, &self.memory),
            ] {
                if enabled && !classifier.supports(name) {
                    return Err(UsageError::Unsupported(name.clone(), resource));
                }
            }
        }
        Ok(())
    }
}

impl<'a> UsageScope<'a> {
    pub fn disk(self) -> Option<&'a DiskTree> {
        match self {
            Self::DiskCpu(tree) | Self::DiskMemory(tree) | Self::DiskAndProcesses(tree) => {
                Some(tree)
            }
            Self::Processes => None,
        }
    }

    fn cpu(self) -> bool {
        !matches!(self, Self::DiskMemory(_))
    }
    fn memory(self) -> bool {
        !matches!(self, Self::DiskCpu(_))
    }
}

impl<T: Copy + Default + PartialOrd + std::ops::AddAssign> Coverage<T> {
    fn new(detailed: bool) -> Self {
        Self {
            attribution: detailed.then(Attribution::default),
            ..Self::default()
        }
    }

    fn observe(
        &mut self,
        marks: &BTreeMap<String, String>,
        route: &[Option<String>],
        weight: T,
    ) -> bool {
        let positive = weight > T::default();
        self.total += weight;
        self.positive_processes += usize::from(positive);
        if let Some(attribution) = &mut self.attribution {
            attribution.observe(marks, weight, positive);
        }
        if route.iter().any(Option::is_some) {
            self.classified += weight;
            self.classified_processes += 1;
            self.classified_positive_processes += usize::from(positive);
        }
        positive
    }
}

pub const FALLBACK_MARKS: &[&str] = &[
    "",
    "Browser",
    "Homebrew",
    "Electron",
    "Google",
    "macOS",
    "System",
    "Other",
    "Unknown",
    "Unclassified",
    "Apps",
    "System & Apps",
];

impl<T: Copy + std::ops::AddAssign> Attribution<T> {
    fn observe(&mut self, marks: &BTreeMap<String, String>, weight: T, positive: bool) {
        let specific = |name: &str| {
            marks.get(name).is_some_and(|mark| {
                !FALLBACK_MARKS
                    .iter()
                    .any(|fallback| mark.trim().eq_ignore_ascii_case(fallback))
            })
        };
        let tool = specific(TOOL);
        let project = specific(PROJECT);
        let workspace = marks.contains_key(WORKSPACE);
        if tool {
            self.tool += weight;
        }
        if project {
            self.project += weight;
        }
        if workspace {
            self.workspace += weight;
        }
        if tool || project {
            self.tool_or_project += weight;
            self.attributed_processes += 1;
            self.attributed_positive_processes += usize::from(positive);
        } else if marks.contains_key(TOOL) || marks.contains_key(PROJECT) {
            self.fallback_only += weight;
        } else if workspace {
            self.workspace_only += weight;
        } else {
            self.unclassified += weight;
        }
    }
}

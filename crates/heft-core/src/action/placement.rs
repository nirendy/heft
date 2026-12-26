use super::{PlacementChange, PlacementFailure, PlacementProblem};
use crate::safety::is_exact_path;
use serde::{Deserialize, Serialize, Serializer};
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "WireReport")]
pub struct PlacementReport {
    change: PlacementChange,
    placed: Vec<Placement>,
    failures: Vec<PlacementFailure>,
    cancelled: bool,
}

#[derive(Debug, Clone)]
pub struct Placement {
    pub source: PlacementSource,
    pub to: String,
}

#[derive(Debug, Clone)]
pub enum PlacementSource {
    NewFolder,
    Copied(String),
    Relocated(String),
    MovedByCopy(String),
    OriginalLeft(String),
}

impl PlacementReport {
    pub fn new(
        change: PlacementChange,
        placed: Vec<Placement>,
        failures: Vec<PlacementFailure>,
        cancelled: bool,
    ) -> Result<Self, &'static str> {
        use PlacementChange::*;
        use PlacementSource as Source;
        if matches!(change, Renamed | FolderCreated)
            && (placed.len() + failures.len() != 1 || cancelled)
        {
            return Err("invalid single placement");
        }
        let mut originals = HashSet::new();
        for item in &placed {
            match (change, &item.source) {
                (FolderCreated, Source::NewFolder)
                | (Renamed | Moved, Source::Relocated(_))
                | (Copied, Source::Copied(_))
                | (Moved, Source::MovedByCopy(_)) => {}
                (Moved, Source::OriginalLeft(from)) if originals.insert(Path::new(from)) => {}
                _ => return Err("inconsistent placement"),
            }
        }
        for failure in &failures {
            if failure.problem == PlacementProblem::OriginalLeft
                && !Path::new(&failure.path)
                    .ancestors()
                    .any(|path| originals.remove(path))
            {
                return Err("unexpected original left");
            }
        }
        if !originals.is_empty() {
            return Err("missing original left failure");
        }
        Ok(Self {
            change,
            placed,
            failures,
            cancelled,
        })
    }

    pub fn change(&self) -> PlacementChange {
        self.change
    }

    pub fn placed(&self) -> &[Placement] {
        &self.placed
    }

    pub fn failures(&self) -> &[PlacementFailure] {
        &self.failures
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled
    }

    pub fn completed(&self) -> usize {
        self.placed
            .iter()
            .filter(|p| !matches!(p.source, PlacementSource::OriginalLeft(_)))
            .count()
    }

    pub fn source_filter(&self) -> Option<impl Fn(&str) -> bool + '_> {
        let changed: HashSet<_> = self
            .placed
            .iter()
            .filter_map(Placement::changed_source)
            .map(Path::new)
            .collect();
        if changed.is_empty() {
            return None;
        }
        Some(move |path: &str| Path::new(path).ancestors().all(|p| !changed.contains(p)))
    }
}

impl Placement {
    pub fn changed_source(&self) -> Option<&str> {
        match &self.source {
            PlacementSource::NewFolder | PlacementSource::Copied(_) => None,
            PlacementSource::Relocated(from)
            | PlacementSource::MovedByCopy(from)
            | PlacementSource::OriginalLeft(from) => Some(from),
        }
    }

    pub fn from(&self) -> Option<&str> {
        match &self.source {
            PlacementSource::Copied(from) => Some(from),
            _ => self.changed_source(),
        }
    }
}

#[derive(Deserialize)]
struct WireReport {
    change: PlacementChange,
    placed: Vec<WirePlacement<String>>,
    failures: Vec<PlacementFailure>,
    cancelled: bool,
}

#[derive(Serialize, Deserialize)]
struct WirePlacement<T> {
    from: Option<T>,
    to: T,
    copied: bool,
    original_left: bool,
}

impl TryFrom<WireReport> for PlacementReport {
    type Error = &'static str;

    fn try_from(report: WireReport) -> Result<Self, Self::Error> {
        use PlacementSource::*;
        let invalid = |path: &str| !is_exact_path(path) || Path::new(path).file_name().is_none();
        let mut placed = Vec::with_capacity(report.placed.len());
        for item in report.placed {
            let parent = Path::new(&item.to).parent();
            let invalid_source =
                |from: &str| invalid(from) || parent.is_some_and(|p| p.starts_with(from));
            if invalid(&item.to) || item.from.as_deref().is_some_and(invalid_source) {
                return Err("invalid placement path");
            }
            let source = match (item.from, item.copied, item.original_left) {
                (None, false, false) => NewFolder,
                (Some(from), false, false) => Relocated(from),
                (Some(from), true, false) => MovedByCopy(from),
                (Some(from), true, true) if report.change == PlacementChange::Copied => {
                    Copied(from)
                }
                (Some(from), true, true) => OriginalLeft(from),
                _ => return Err("invalid placement flags"),
            };
            placed.push(Placement {
                source,
                to: item.to,
            });
        }
        Self::new(report.change, placed, report.failures, report.cancelled)
    }
}

impl Serialize for Placement {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use PlacementSource::*;
        let (copied, original_left) = match self.source {
            NewFolder | Relocated(_) => (false, false),
            MovedByCopy(_) => (true, false),
            Copied(_) | OriginalLeft(_) => (true, true),
        };
        WirePlacement {
            from: self.from(),
            to: &self.to,
            copied,
            original_left,
        }
        .serialize(serializer)
    }
}

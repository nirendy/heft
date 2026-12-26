pub use classifier::KnownPaths;
pub use config::{
    default_lens_config_path, load_or_create_config, read_or_create, save_config,
    save_if_unchanged, save_keeping_a_copy,
};
pub use explain::{Evidence, ParentMark, PassedOver, RuleMatch};
pub use matches::{LensFilters, LensMatches, passes};
pub use notes::{MovedNote, MovedNotes, WrittenNote, check_literal_path};
pub use reach::{FileReach, ProcessReach, Reach, Seen, process_rule};
pub use rules::RuleKind;
pub use starter::starter_config;
pub use types::{
    CoverageAudit, DeriveRule, DimensionCoverage, DimensionDef, DimensionPolicy, LensConfig,
    LensConflict, LensExplainRow, LensGap, LensRoute, LensViewDef, MarkedPlace, RuleScope,
};

mod classifier;
mod cleanup;
mod config;
mod explain;
mod matches;
mod notes;
mod project;
mod reach;
mod rules;
mod starter;
mod types;

use anyhow::Result;
use classifier::{FolderMarks, LensClassifier};
use heft_core::resources::ProcessInfo;
use heft_core::snapshot::{ChangeMetric, SnapshotDiff};
use heft_core::tree::{DiskTree, NodeId, VirtualTree};
use heft_core::{HostId, Resource};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct LensEngine {
    host: HostId,
    config: LensConfig,
    disk: LensClassifier,
    processes: BTreeMap<Resource, LensClassifier>,
    holders: Vec<String>,
}

impl LensEngine {
    pub fn from_yaml(bytes: &[u8]) -> Result<Self> {
        Self::new(config::parse_config(bytes)?)
    }

    pub fn new(config: LensConfig) -> Result<Self> {
        Self::for_host(config, HostId::LOCAL)
    }

    fn for_host(config: LensConfig, host: HostId) -> Result<Self> {
        let disk = LensClassifier::compile(&config, Resource::Disk, &host)?;
        let compiled =
            |resource| Ok((resource, LensClassifier::compile(&config, resource, &host)?));
        let processes = Resource::OF_PROCESSES.map(compiled);
        let processes = processes.into_iter().collect::<Result<_>>()?;
        Ok(Self {
            holders: config.collections(&host),
            host,
            config,
            disk,
            processes,
        })
    }

    fn classifier(&self, resource: Resource) -> &LensClassifier {
        self.processes.get(&resource).unwrap_or(&self.disk)
    }

    pub fn load_or_default(path: &Path, home: &str) -> Result<Self> {
        let config = load_or_create_config(path, home)?;
        Self::new(config)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        save_config(path, &self.config)
    }

    pub fn config(&self) -> &LensConfig {
        &self.config
    }

    pub fn host(&self) -> &HostId {
        &self.host
    }

    pub fn collections(&self) -> &[String] {
        &self.holders
    }

    pub fn into_config(self) -> LensConfig {
        self.config
    }

    pub fn classify_path(&self, path: &str) -> BTreeMap<String, String> {
        self.disk.classify_path(path)
    }

    pub fn classify_inside<'a>(
        &self,
        folder: &str,
        paths: impl Iterator<Item = &'a str>,
    ) -> Vec<Arc<BTreeMap<String, String>>> {
        let folder = FolderMarks::at(&self.disk, folder);
        paths
            .map(|path| folder.enter(&self.disk, path).marks.clone())
            .collect()
    }

    pub fn find_matches(&self, tree: &DiskTree, filters: &LensFilters) -> LensMatches {
        LensMatches::find(tree, &self.disk, filters)
    }

    pub fn explain_path(&self, path: &str) -> Vec<LensExplainRow> {
        self.disk.explain_path(path)
    }

    pub fn notes(&self, path: &str) -> BTreeMap<String, String> {
        self.disk.notes(path)
    }

    pub fn note_set_here(&self, dimension: &str, path: &str) -> Option<String> {
        self.disk.note_set_here(dimension, path)
    }

    pub fn note_is_for_others(&self, dimension: &str, path: &str) -> bool {
        self.disk.note_is_for_others(dimension, path)
    }

    pub fn classify_processes(
        &self,
        processes: &[ProcessInfo],
        resource: Resource,
        known: &mut KnownPaths,
    ) -> Vec<Arc<BTreeMap<String, String>>> {
        self.classifier(resource)
            .classify_processes(processes, known)
    }

    pub fn explain_process(
        &self,
        process: &ProcessInfo,
        processes: &[ProcessInfo],
        resource: Resource,
    ) -> Vec<LensExplainRow> {
        self.classifier(resource)
            .explain_process(process, processes)
    }

    pub fn project_disk(
        &self,
        tree: &DiskTree,
        route: &LensRoute,
        max_location_depth: usize,
    ) -> VirtualTree {
        self.project_folder(tree, tree.root, route, max_location_depth)
    }

    pub fn project_folder(
        &self,
        tree: &DiskTree,
        folder: NodeId,
        route: &LensRoute,
        max_location_depth: usize,
    ) -> VirtualTree {
        project::project_disk_tree(tree, folder, &self.disk, route, max_location_depth)
    }

    pub fn at(&self, host: &HostId, home: &str) -> Result<Self> {
        let config = LensConfig {
            home: home.to_owned(),
            ..self.config.clone()
        };
        Self::for_host(config, host.clone())
    }

    pub fn project_diff(
        &self,
        diff: &SnapshotDiff,
        route: &LensRoute,
        metric: ChangeMetric,
        max_location_depth: usize,
    ) -> VirtualTree {
        project::project_diff_tree(diff, &self.disk, route, metric, max_location_depth)
    }

    pub fn project_process_diff(
        &self,
        diff: &SnapshotDiff,
        route: &LensRoute,
        resource: Resource,
        change_metric: ChangeMetric,
    ) -> VirtualTree {
        let clf = self.classifier(resource);
        project::project_process_diff_tree(diff, clf, route, resource, change_metric)
    }

    pub fn project_processes(
        &self,
        processes: &[ProcessInfo],
        route: &LensRoute,
        resource: Resource,
    ) -> VirtualTree {
        let clf = self.classifier(resource);
        project::project_processes(processes, clf, route, resource)
    }

    pub fn audit_disk(&self, tree: &DiskTree) -> CoverageAudit {
        self.disk.audit_disk_tree(tree)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_core::tree::NodeKind;

    #[test]
    fn test_lens_engine_end_to_end() {
        let cfg = starter_config("/Users/example");
        let engine = LensEngine::new(cfg).unwrap();

        let marks = engine.classify_path("/Users/example/repos/heft/target/debug/heft");
        assert_eq!(marks.get("Project").map(String::as_str), Some("heft"));
        assert_eq!(marks.get("Care").map(String::as_str), Some("Regenerable"));

        let mut tree = DiskTree::new("/Users/example/repos");
        let heft = tree.add_child(
            0,
            "heft".into(),
            NodeKind::Dir,
            heft_core::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        let target = tree.add_child(
            heft,
            "target".into(),
            NodeKind::Dir,
            heft_core::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        tree.add_child(
            target,
            "bin".into(),
            NodeKind::File,
            heft_core::tree::EntryStats {
                logical_size: 1000,
                allocated_size: 8192,
                file_count: 1,
                mtime: 0,
            },
        );
        tree.finalize_sizes();

        let route = LensRoute {
            arrange: vec!["Care".into(), "Project".into()],
            filters: BTreeMap::new(),
        };
        let vtree = engine.project_disk(&tree, &route, 6);
        assert_eq!(vtree.nodes[0].size, 8192);
        assert_eq!(vtree.nodes[vtree.nodes[0].children[0]].label, "Regenerable");

        let audit = engine.audit_disk(&tree);
        assert_eq!(audit.total_bytes, 8192);
        assert_eq!(audit.any_marked_bytes, 8192);
    }
}

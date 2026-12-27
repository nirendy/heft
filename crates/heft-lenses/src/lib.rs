pub use config::{default_lens_config_path, load_or_create_config, save_config, starter_config};
pub use types::{
    CoverageAudit, DeriveRule, DimensionCoverage, DimensionDef, DimensionPolicy, LensConfig,
    LensConflict, LensExplainRow, LensFilter, LensGap, LensRoute, LensViewDef, ProcessMetric,
    ResourceKind,
};

mod classifier;
mod config;
mod project;
mod rules;
mod types;

use anyhow::Result;
use classifier::LensClassifier;
use heft_core::resources::ProcessInfo;
use heft_core::snapshot::{ChangeMetric, SnapshotDiff};
use heft_core::tree::{DiskTree, VirtualTree};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct LensEngine {
    config: LensConfig,
    disk: LensClassifier,
    cpu: LensClassifier,
    memory: LensClassifier,
}

impl LensEngine {
    pub fn new(config: LensConfig) -> Result<Self> {
        let disk = LensClassifier::compile(&config, ResourceKind::Disk)?;
        let cpu = LensClassifier::compile(&config, ResourceKind::Cpu)?;
        let memory = LensClassifier::compile(&config, ResourceKind::Memory)?;
        Ok(Self {
            config,
            disk,
            cpu,
            memory,
        })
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

    pub fn into_config(self) -> LensConfig {
        self.config
    }

    pub fn classify_path(&self, path: &str) -> BTreeMap<String, String> {
        self.disk.classify_path(path)
    }

    pub fn explain_path(&self, path: &str) -> Vec<LensExplainRow> {
        self.disk.explain_path(path)
    }

    pub fn classify_process(
        &self,
        proc: &ProcessInfo,
        metric: ProcessMetric,
    ) -> BTreeMap<String, String> {
        match metric {
            ProcessMetric::Cpu => self.cpu.classify_process(proc),
            ProcessMetric::Memory => self.memory.classify_process(proc),
        }
    }

    pub fn explain_process(
        &self,
        proc: &ProcessInfo,
        metric: ProcessMetric,
    ) -> Vec<LensExplainRow> {
        match metric {
            ProcessMetric::Cpu => self.cpu.explain_process(proc),
            ProcessMetric::Memory => self.memory.explain_process(proc),
        }
    }

    pub fn project_disk(
        &self,
        tree: &DiskTree,
        route: &LensRoute,
        max_location_depth: usize,
    ) -> VirtualTree {
        project::project_disk_tree(tree, &self.disk, route, max_location_depth)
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
        proc_metric: ProcessMetric,
        change_metric: ChangeMetric,
    ) -> VirtualTree {
        let clf = match proc_metric {
            ProcessMetric::Cpu => &self.cpu,
            ProcessMetric::Memory => &self.memory,
        };
        project::project_process_diff_tree(diff, clf, route, proc_metric, change_metric)
    }

    pub fn project_processes(
        &self,
        processes: &[ProcessInfo],
        route: &LensRoute,
        metric: ProcessMetric,
    ) -> VirtualTree {
        let clf = match metric {
            ProcessMetric::Cpu => &self.cpu,
            ProcessMetric::Memory => &self.memory,
        };
        project::project_processes(processes, clf, route, metric)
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
    fn nested_patterns_preserve_material_and_derived_care() {
        let config = LensConfig {
            home: "/fixture".into(),
            dimensions: vec![
                DimensionDef {
                    dimension: "Material".into(),
                    policy: DimensionPolicy::default(),
                    marks: BTreeMap::from([
                        ("Cache".into(), vec!["**/cache/**".into()]),
                        ("Output".into(), vec!["**/dist/**".into()]),
                        ("Pinned".into(), vec!["~/repo/cache/pinned".into()]),
                    ]),
                    each: vec!["~/repo/cache/groups/*".into()],
                    derive: None,
                },
                DimensionDef {
                    dimension: "Care".into(),
                    policy: DimensionPolicy::default(),
                    marks: BTreeMap::new(),
                    each: vec![],
                    derive: Some(DeriveRule {
                        from: "Material".into(),
                        map: BTreeMap::from([
                            ("Cache".into(), "Rebuild".into()),
                            ("Output".into(), "Review".into()),
                        ]),
                    }),
                },
            ],
            views: vec![],
        };
        let engine = LensEngine::new(config).unwrap();
        let path = "/fixture/repo/cache/dist/item";
        let marks = engine.classify_path(path);
        assert_eq!(
            (marks["Material"].as_str(), marks["Care"].as_str()),
            ("Cache", "Rebuild")
        );
        let rows = engine.explain_path(path);
        assert_eq!(rows[0].rule.as_deref(), Some("**/cache/**"));
        assert_eq!(rows[0].set_at.as_deref(), Some("/fixture/repo/cache"));
        assert_eq!(rows[1].mark.as_deref(), Some("Rebuild"));
        for (suffix, expected) in [
            ("pinned/dist", "Pinned"),
            ("groups/dist", "Output"),
            ("groups/one/dist", "one"),
        ] {
            let path = format!("/fixture/repo/cache/{suffix}");
            assert_eq!(engine.classify_path(&path)["Material"], expected);
        }

        let mut tree = DiskTree::new("/fixture/repo");
        let stats = |bytes| heft_core::tree::EntryStats {
            logical_size: bytes,
            allocated_size: bytes,
            file_count: 1,
            mtime: 0,
        };
        let cache = tree.add_child(0, "cache".into(), NodeKind::Dir, stats(0));
        for (parent, bytes) in [(cache, 12), (0, 5)] {
            let dist = tree.add_child(parent, "dist".into(), NodeKind::Dir, stats(0));
            tree.add_child(dist, "item".into(), NodeKind::File, stats(bytes));
        }
        tree.finalize_sizes();
        let audit = engine.audit_disk(&tree);
        let care = &audit.dimensions[1];
        for (mark, bytes) in [("Rebuild", 12), ("Review", 5)] {
            assert!(care.mark_totals.contains(&(Some(mark.into()), bytes, 1)));
        }
    }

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

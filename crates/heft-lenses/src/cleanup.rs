use crate::{DimensionDef, LensConfig, LensEngine, LensFilters};
use heft_core::cleanable::CleanableFinding;
use heft_core::safety::{Caution, Protection, SafetyVerdict, path_protection};
use heft_core::tree::{DiskTree, NodeId, NodeKind};
use std::cmp::Reverse;
use std::path::Path;

impl LensConfig {
    pub fn cleanup_lens(&self) -> Option<(&DimensionDef, &str)> {
        self.dimensions_for(heft_core::Resource::Disk)
            .find_map(|dim| Some((dim, dim.policy.highlight_mark.as_deref()?)))
    }
}

impl LensEngine {
    pub fn protection(&self, path: &str) -> Option<Protection> {
        let holds_shared = || self.holders.iter().any(|h| Path::new(h).starts_with(path));
        path_protection(path, Some(&self.config().home))
            .or_else(|| holds_shared().then_some(Protection::SharedFolder))
    }

    pub fn path_safety(&self, path: &str) -> SafetyVerdict {
        let lenses = self.config();
        if let Some(reason) = self.protection(path) {
            return SafetyVerdict::Protected(reason);
        }
        if !Path::new(path).starts_with(&lenses.home) {
            return SafetyVerdict::Caution(Caution::SharedSoftware);
        }
        match lenses.cleanup_lens() {
            Some((dim, mark))
                if self
                    .classify_path(path)
                    .get(&dim.dimension)
                    .map(String::as_str)
                    != Some(mark) =>
            {
                SafetyVerdict::Caution(Caution::NotRegenerable)
            }
            _ => SafetyVerdict::Safe,
        }
    }

    pub fn find_cleanable(&self, tree: &DiskTree) -> Vec<CleanableFinding> {
        let Some((dim, mark)) = self.config().cleanup_lens() else {
            return Vec::new();
        };
        let source = dim
            .derive
            .as_ref()
            .map_or(&dim.dimension, |rule| &rule.from);
        let filters = LensFilters::from([(dim.dimension.clone(), Some(mark.to_owned()))]);
        let matches = self.find_matches(tree, &filters);
        let mut findings = Vec::new();
        let mut pending: Vec<NodeId> = tree.children(tree.root);
        while let Some(id) = pending.pop() {
            let bytes = matches.bytes(id);
            let node = tree.get(id);
            if bytes == 0 || node.kind == NodeKind::SmallFiles {
                continue;
            }
            let path = tree.full_path(id);
            let is_whole = matches.passes(id) && bytes == node.allocated_size;
            let rows = if is_whole {
                self.explain_path(&path)
            } else {
                Vec::new()
            };
            let reason = rows.into_iter().find(|row| row.dimension == *source);
            let marks_contents = reason.as_ref().is_some_and(|row| {
                let rule = row.rule.as_deref().unwrap_or_default();
                rule.ends_with("/**") && row.set_at.as_deref() == Some(path.as_str())
            });
            let safety = self.path_safety(&path);
            let children = tree.children(id);
            let is_holder = marks_contents || safety.is_protected();
            if !is_whole || (is_holder && !children.is_empty()) {
                pending.extend(children);
                continue;
            }
            let (category, rule) = reason.map_or((None, None), |row| (row.mark, row.rule));
            findings.push(CleanableFinding {
                node_id: id,
                category: category.unwrap_or_else(|| mark.to_owned()),
                description: rule.unwrap_or_default(),
                bytes,
                safety,
                path,
            });
        }
        findings.sort_by_key(|finding| Reverse(finding.bytes));
        findings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::starter_config;
    use heft_core::tree::EntryStats;

    fn engine(home: &str) -> LensEngine {
        LensEngine::new(starter_config(home)).unwrap()
    }

    #[test]
    fn rules_decide_what_needs_a_second_look_on_any_system() {
        for home in ["/Users/example", "/home/example"] {
            let engine = engine(home);
            let verdict = |path: &str| engine.path_safety(&format!("{home}/{path}"));
            for kept in [
                "Documents/report.pdf",
                ".ssh/id_ed25519",
                "repos/app/main.rs",
                "Library/Application Support/App/data.db",
                "Documents-old/target",
                "unknown",
            ] {
                assert!(verdict(kept).is_caution(), "{kept}");
            }
            for safe in [
                ".cache/tool",
                "repos/app/target",
                "Library/Caches/com.example",
                "Library/Application Support/App/Code Cache",
            ] {
                assert_eq!(verdict(safe), SafetyVerdict::Safe, "{safe}");
            }
        }
    }

    #[test]
    fn folders_that_many_apps_share_are_never_removed_whole() {
        let engine = engine("/Users/example");
        for shared in [
            "/Applications",
            "/Users/example",
            "/Users/example/Library",
            "/Users/example/Library/Application Support",
            "/Users/example/repos",
        ] {
            assert!(engine.path_safety(shared).is_protected(), "{shared}");
        }
        assert!(engine.path_safety("/opt/tool/bin").is_caution());
    }

    #[test]
    fn a_config_with_other_names_works_the_same() {
        let rules = "
home: /home/example
dimensions:
- dimension: Keep it?
  policy: {highlight_mark: Can go}
  marks:
    Can go: ['~/scratch/**', '~/work/**/out']
  each: []
";
        let engine = LensEngine::new(serde_yaml_ng::from_str(rules).unwrap()).unwrap();
        let mut tree = DiskTree::new("/home/example");
        for path in [
            "scratch/old/a",
            "scratch/new/b",
            "work/app/out/c",
            "work/app/src/d",
        ] {
            let mut at = tree.root;
            let parts: Vec<&str> = path.split('/').collect();
            for (depth, name) in parts.iter().enumerate() {
                let known = tree
                    .children(at)
                    .into_iter()
                    .find(|&id| tree.get(id).name == *name);
                let is_file = depth + 1 == parts.len();
                let kind = if is_file {
                    NodeKind::File
                } else {
                    NodeKind::Dir
                };
                let size = u64::from(is_file) * 4096;
                let stats = EntryStats {
                    logical_size: size,
                    allocated_size: size,
                    file_count: u64::from(is_file),
                    mtime: 0,
                };
                at = known.unwrap_or_else(|| tree.add_child(at, (*name).into(), kind, stats));
            }
        }
        tree.finalize_sizes();
        let mut found: Vec<_> = engine
            .find_cleanable(&tree)
            .into_iter()
            .map(|finding| (finding.path, finding.category))
            .collect();
        found.sort();
        let can_go = |path: &str| (format!("/home/example/{path}"), "Can go".to_owned());
        assert_eq!(
            found,
            [
                can_go("scratch/new"),
                can_go("scratch/old"),
                can_go("work/app/out")
            ]
        );
    }
}

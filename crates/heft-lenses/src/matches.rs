use crate::classifier::{FolderMarks, LensClassifier};
use heft_core::tree::{DiskTree, NodeId, NodeKind};
use std::cmp::Reverse;
use std::collections::BTreeMap;

pub type LensFilters = BTreeMap<String, Option<String>>;

pub fn passes(filters: &LensFilters, marks: &BTreeMap<String, String>) -> bool {
    filters
        .iter()
        .all(|(dimension, mark)| marks.get(dimension) == mark.as_ref())
}

#[derive(Debug)]
pub struct LensMatches {
    bytes: Vec<u64>,
    passes: Vec<bool>,
}

impl LensMatches {
    pub(crate) fn find(tree: &DiskTree, lens: &LensClassifier, filters: &LensFilters) -> Self {
        let lens = &lens.narrowed_to(filters.keys().map(String::as_str));
        let mut found = Self {
            bytes: vec![0; tree.nodes.len()],
            passes: vec![false; tree.nodes.len()],
        };
        let root = tree.full_path(tree.root);
        let mut pending = vec![(tree.root, FolderMarks::at(lens, &root), root)];
        let mut order = Vec::new();
        while let Some((id, folder, path)) = pending.pop() {
            found.passes[id as usize] = passes(filters, &folder.marks);
            let children = tree.children(id);
            if children.is_empty() {
                if found.passes[id as usize] {
                    found.bytes[id as usize] = tree.get(id).allocated_size;
                }
                continue;
            }
            order.push(id);
            for child in children {
                let node = tree.get(child);
                let inside = format!("{}/{}", path.trim_end_matches('/'), node.name);
                let marks = if node.kind == NodeKind::SmallFiles {
                    folder.clone()
                } else {
                    folder.enter(lens, &inside)
                };
                if matches!(node.kind, NodeKind::Dir | NodeKind::Mount) {
                    pending.push((child, marks, inside));
                } else if passes(filters, &marks.marks) {
                    found.passes[child as usize] = true;
                    found.bytes[child as usize] = node.allocated_size;
                }
            }
        }
        for id in order.into_iter().rev() {
            found.bytes[id as usize] = tree
                .children(id)
                .into_iter()
                .map(|child| found.bytes[child as usize])
                .sum();
        }
        found
    }

    pub fn bytes(&self, id: NodeId) -> u64 {
        self.bytes[id as usize]
    }

    pub fn passes(&self, id: NodeId) -> bool {
        self.passes[id as usize]
    }

    pub fn places(&self, tree: &DiskTree, folder: NodeId, limit: usize) -> Vec<NodeId> {
        let mut places = Vec::new();
        let mut pending = tree.children(folder);
        while let Some(id) = pending.pop() {
            let matched = self.bytes(id);
            if matched == 0 {
                continue;
            }
            let mostly = matched >= tree.get(id).allocated_size / 2;
            if self.passes[id as usize] && mostly {
                places.push(id);
            } else {
                pending.extend(tree.children(id));
            }
        }
        places.retain(|&id| tree.get(id).kind != NodeKind::SmallFiles);
        places.sort_by_key(|&id| Reverse(self.bytes(id)));
        places.truncate(limit);
        places
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LensEngine, starter_config};
    use heft_core::tree::EntryStats;

    const HOME: &str = "/Users/example";

    fn stats(size: u64) -> EntryStats {
        EntryStats {
            logical_size: size,
            allocated_size: size,
            file_count: u64::from(size > 0),
            mtime: 0,
        }
    }

    fn home() -> DiskTree {
        let mut tree = DiskTree::new(HOME);
        for (project, source, build) in [("one", 10, 400), ("two", 20, 900)] {
            let repos = tree
                .find_by_path(&format!("{HOME}/repos"))
                .unwrap_or_else(|| tree.add_child(0, "repos".into(), NodeKind::Dir, stats(0)));
            let folder = tree.add_child(repos, project.into(), NodeKind::Dir, stats(0));
            tree.add_child(folder, "main.rs".into(), NodeKind::File, stats(source));
            let target = tree.add_child(folder, "target".into(), NodeKind::Dir, stats(0));
            tree.add_child(target, "app.o".into(), NodeKind::File, stats(build));
        }
        tree.finalize_sizes();
        tree
    }

    #[test]
    fn a_mark_filter_measures_folders_and_gathers_its_places() {
        let engine = LensEngine::new(starter_config(HOME)).unwrap();
        let tree = home();
        let filters = LensFilters::from([("Care".into(), Some("Regenerable".into()))]);
        let found = engine.find_matches(&tree, &filters);
        let at = |path: &str| tree.find_by_path(&format!("{HOME}/{path}")).unwrap();
        assert_eq!(found.bytes(tree.root), 1300);
        assert_eq!(found.bytes(at("repos/one")), 400);
        assert_eq!(found.bytes(at("repos/one/main.rs")), 0);
        let places = found.places(&tree, tree.root, 10);
        assert_eq!(places, [at("repos/two/target"), at("repos/one/target")]);
        assert_eq!(found.places(&tree, at("repos/one"), 10).len(), 1);
        assert_eq!(found.places(&tree, tree.root, 1), [at("repos/two/target")]);
    }

    #[test]
    fn live_entries_inherit_the_marks_of_their_folder() {
        let engine = LensEngine::new(starter_config(HOME)).unwrap();
        let folder = format!("{HOME}/repos/one");
        let paths = [format!("{folder}/target"), format!("{folder}/main.rs")];
        let marks = engine.classify_inside(&folder, paths.iter().map(String::as_str));
        for (path, marks) in paths.iter().zip(&marks) {
            assert_eq!(**marks, engine.classify_path(path));
        }
        assert_eq!(marks[0]["Care"], "Regenerable");
        assert_eq!(marks[1]["Project"], "one");
    }
}

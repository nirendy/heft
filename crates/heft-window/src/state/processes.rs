use super::PaneState;
use crate::activity_bar::ShownUse;
use crate::process_rows::{ProcessMarks, ProcessSearch, RowKey, SampleKey};
use heft_application::Change;
use heft_core::resources::{ProcessId, ProcessInfo};
use heft_core::tree::{VirtualNode, VirtualNodeId, VirtualNodeKind, VirtualTree};
use heft_core::{HostId, Resource};
use heft_lenses::{LensEngine, LensRoute, ProcessGrouping};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub(super) struct ProcessProjection {
    host: HostId,
    sample: SampleKey,
    resource: Resource,
    rules: u64,
    route: LensRoute,
    layout: ProcessGrouping,
    query: String,
    group: Option<String>,
    columns: Vec<String>,
    tree: Arc<VirtualTree>,
    shares: Option<Arc<[f32]>>,
}

impl PaneState {
    pub fn process_marks(
        &mut self,
        engine: &LensEngine,
        resource: Resource,
    ) -> Option<Arc<ProcessMarks>> {
        let shown = self.shown_use.as_ref()?;
        let (snap, key) = (&shown.sample, shown.key);
        let known = self.process_marks.take();
        let marks = known
            .clone()
            .filter(|known| known.is_for(&snap.host.id, key, engine, resource))
            .unwrap_or_else(|| {
                let marks = ProcessMarks::new(known.as_deref(), snap, key, engine, resource);
                Arc::new(marks)
            });
        self.process_marks = Some(marks.clone());
        Some(marks)
    }

    pub fn selected_process(&self) -> Option<ProcessId> {
        match self.selected_row {
            Some(RowKey::Process(pid)) => Some(pid),
            _ => None,
        }
    }

    pub fn process_root(&self, tree: &VirtualTree) -> VirtualNodeId {
        self.process_group
            .as_ref()
            .and_then(|name| {
                tree.nodes.iter().position(|node| match &node.kind {
                    VirtualNodeKind::ProcessGroup { name: group } => group == name,
                    VirtualNodeKind::ProcessFamily { .. } => node.label == *name,
                    _ => false,
                })
            })
            .unwrap_or(tree.root)
    }

    pub fn selected_process_node(&self, tree: &VirtualTree) -> Option<VirtualNodeId> {
        match self.selected_row.as_ref()? {
            RowKey::Process(pid) => {
                let root = self.process_root(tree);
                tree.nodes.iter().position(|n| n.id != root && matches!(n.kind,
                    VirtualNodeKind::Process {id} | VirtualNodeKind::ProcessFamily {id} if id == *pid))
            }
            RowKey::Group(address) => tree.find_by_address(address),
        }
    }

    pub fn select_process_node(&mut self, node: &VirtualNode) {
        let key = RowKey::from(node);
        self.reveal_selection = true;
        self.selected_row = Some(key);
    }

    pub fn open_process_node(&mut self, tree: &VirtualTree, id: VirtualNodeId) {
        let Some(node) = tree.get(id) else { return };
        if matches!(node.kind, VirtualNodeKind::Process { .. }) {
            self.select_process_node(node);
            return;
        }
        let root = self.process_root(tree);
        for ancestor in tree
            .path_to_root(id)
            .into_iter()
            .skip_while(|&n| n != root)
            .skip(1)
        {
            self.process_parents
                .push(RowKey::from(&tree.nodes[ancestor]));
            match &tree.nodes[ancestor].kind {
                VirtualNodeKind::DimensionBucket { dimension, mark } => {
                    self.route.narrow(dimension, mark.as_deref())
                }
                VirtualNodeKind::ProcessFamily { .. } => {
                    self.process_group = Some(tree.nodes[ancestor].label.clone())
                }
                VirtualNodeKind::ProcessGroup { name } => self.process_group = Some(name.clone()),
                _ => {}
            }
        }
        self.selected_row = None;
    }

    fn last_process_group(&self) -> Option<&String> {
        self.route
            .arrange
            .iter()
            .rev()
            .find(|key| self.route.filters.contains_key(*key))
    }

    pub fn can_go_up_processes(&self) -> bool {
        self.process_group.is_some() || self.last_process_group().is_some()
    }

    pub fn go_up_processes(&mut self) {
        if let Some(cached) = &self.process_projection
            && self.process_group.is_some()
            && cached.layout == ProcessGrouping::Tree
        {
            let tree = &cached.tree;
            let root = self.process_root(tree);
            self.process_group = tree.nodes[root]
                .parent
                .map(|id| &tree.nodes[id])
                .filter(|n| matches!(n.kind, VirtualNodeKind::ProcessFamily { .. }))
                .map(|n| n.label.clone());
        } else if self.process_group.take().is_none()
            && let Some(key) = self.last_process_group().cloned()
        {
            self.route.filters.remove(&key);
        }
        self.selected_row = self.process_parents.pop();
        self.reveal_selection = self.selected_row.is_some();
    }

    pub fn process_tree(
        &mut self,
        shown: &ShownUse,
        engine: &LensEngine,
        resource: Resource,
        columns: &[String],
    ) -> (Arc<VirtualTree>, Option<Arc<[f32]>>) {
        let layout = self.process_grouping(resource);
        if let Some(cached) = &self.process_projection
            && cached.host == self.host_id
            && cached.sample == shown.key
            && cached.resource == resource
            && cached.rules == engine.revision()
            && cached.layout == layout
            && cached.route == self.route
            && cached.query == self.search_filter
            && cached.group == self.process_group
            && cached.columns == columns
        {
            return (cached.tree.clone(), cached.shares.clone());
        }
        self.process_marks(engine, resource);
        let tree =
            Arc::new(self.project_processes(&shown.sample.processes, engine, resource, columns));
        if layout == ProcessGrouping::Tree && self.process_root(&tree) == tree.root {
            self.process_group = None;
            self.process_parents
                .retain(|key| matches!(key, RowKey::Group(_)));
        }
        let shares = shown.usual.as_ref().map(|usual| {
            let values: HashMap<_, _> = shown
                .sample
                .processes
                .iter()
                .zip(usual.iter())
                .map(|(p, prior)| (p.identity(), resource.used_by(prior)))
                .collect();
            let mut before = vec![0_u64; tree.nodes.len()];
            for node in tree.nodes.iter().rev() {
                if let VirtualNodeKind::Process { id } = node.kind {
                    before[node.id] = values[&id];
                }
                if let Some(parent) = node.parent {
                    before[parent] += before[node.id];
                }
            }
            tree.nodes
                .iter()
                .zip(before)
                .map(|(node, amount)| {
                    let moved = node.size.cast_signed() - amount.cast_signed();
                    Change::By(moved).share_of(node.size)
                })
                .collect::<Arc<[_]>>()
        });
        self.process_projection = Some(ProcessProjection {
            host: self.host_id.clone(),
            sample: shown.key,
            resource,
            rules: engine.revision(),
            route: self.route.clone(),
            layout,
            query: self.search_filter.clone(),
            group: self.process_group.clone(),
            columns: columns.to_vec(),
            tree: tree.clone(),
            shares: shares.clone(),
        });
        self.proc_tree_version = self.proc_tree_version.wrapping_add(1);
        (tree, shares)
    }

    pub(super) fn project_processes(
        &self,
        processes: &[ProcessInfo],
        engine: &LensEngine,
        resource: Resource,
        columns: &[String],
    ) -> VirtualTree {
        let mut route = self.route.clone();
        engine.config().keep_applicable(&mut route, resource);
        let search = ProcessSearch::new(self.search_filter.trim());
        let layout = self.process_grouping(resource);
        layout.project(
            processes,
            &route.still_to_group(),
            resource,
            |p| {
                self.process_marks.as_ref().map_or_else(
                    || engine.classify_process(p, resource),
                    |m| (**m.of(p)).clone(),
                )
            },
            |p, marks| {
                let inside = self
                    .process_group
                    .as_deref()
                    .is_none_or(|name| match layout {
                        ProcessGrouping::Name => name == p.name,
                        ProcessGrouping::Apps => name == p.app_name(),
                        _ => true,
                    });
                inside && search.matches(p, marks, columns)
            },
        )
    }
}

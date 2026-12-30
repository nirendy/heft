use super::PaneState;
use crate::activity_bar::ShownUse;
use crate::process_rows::{ProcessMarks, ProcessSearch, RowKey, SampleKey};
use heft_application::Change;
use heft_core::resources::ProcessInfo;
use heft_core::tree::{VirtualNode, VirtualNodeId, VirtualNodeKind, VirtualTree};
use heft_core::{HostId, Resource};
use heft_lenses::{LensEngine, LensRoute};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub(super) struct ProcessChart {
    host: HostId,
    sample: SampleKey,
    resource: Resource,
    rules: u64,
    route: LensRoute,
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

    pub fn selected_pid(&self) -> Option<u32> {
        match self.selected_row {
            Some(RowKey::Process(pid)) => Some(pid),
            _ => None,
        }
    }

    pub fn process_root(&self, tree: &VirtualTree) -> VirtualNodeId {
        if let Some(name) = &self.process_group
            && let [id] = tree.children_of(tree.root)
            && matches!(&tree.nodes[*id].kind, VirtualNodeKind::ProcessGroup { name: group } if group == name)
        {
            return *id;
        }
        tree.root
    }

    pub fn selected_process_node(&self, tree: &VirtualTree) -> Option<VirtualNodeId> {
        match self.selected_row.as_ref()? {
            RowKey::Process(pid) => tree
                .nodes
                .iter()
                .position(|n| matches!(n.kind, VirtualNodeKind::Process { pid: id } if id == *pid)),
            RowKey::Group(address) => tree.find_by_address(address),
            RowKey::App(_) => None,
        }
    }

    pub fn select_process_node(&mut self, node: &VirtualNode) {
        self.reveal_selection = matches!(node.kind, VirtualNodeKind::Process { .. });
        self.selected_row = Some(match node.kind {
            VirtualNodeKind::Process { pid } => RowKey::Process(pid),
            _ => RowKey::Group(node.address.clone()),
        });
    }

    pub fn open_process_node(&mut self, tree: &VirtualTree, id: VirtualNodeId) {
        let Some(node) = tree.get(id) else { return };
        if matches!(node.kind, VirtualNodeKind::Process { .. }) {
            self.select_process_node(node);
            return;
        }
        for ancestor in tree.path_to_root(id) {
            match &tree.nodes[ancestor].kind {
                VirtualNodeKind::DimensionBucket { dimension, mark } => {
                    self.route.narrow(dimension, mark.as_deref())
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
        if self.process_group.take().is_none()
            && let Some(key) = self.last_process_group().cloned()
        {
            self.route.filters.remove(&key);
        }
        self.selected_row = None;
    }

    pub fn process_tree(
        &mut self,
        shown: &ShownUse,
        engine: &LensEngine,
        resource: Resource,
        columns: &[String],
    ) -> (Arc<VirtualTree>, Option<Arc<[f32]>>) {
        if let Some(chart) = &self.process_chart
            && chart.host == self.host_id
            && chart.sample == shown.key
            && chart.resource == resource
            && chart.rules == engine.revision()
            && chart.route == self.route
            && chart.query == self.search_filter
            && chart.group == self.process_group
            && chart.columns == columns
        {
            return (chart.tree.clone(), chart.shares.clone());
        }
        let project = |processes: &[ProcessInfo]| {
            self.project_processes(processes, engine, resource, columns)
        };
        let tree = Arc::new(project(&shown.sample.processes));
        let shares = shown.usual.as_ref().map(|usual| {
            let usual = project(usual);
            let usual: HashMap<_, _> = usual
                .nodes
                .iter()
                .map(|node| (node.address.as_str(), node.size))
                .collect();
            let share = |node: &VirtualNode| {
                let before = usual.get(node.address.as_str()).copied().unwrap_or(0);
                let moved = node.size.cast_signed() - before.cast_signed();
                Change::By(moved).share_of(node.size)
            };
            tree.nodes.iter().map(share).collect::<Arc<[_]>>()
        });
        self.process_chart = Some(ProcessChart {
            host: self.host_id.clone(),
            sample: shown.key,
            resource,
            rules: engine.revision(),
            route: self.route.clone(),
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
        engine.project_matching_processes(
            processes,
            &route.still_to_group(),
            resource,
            |p, marks| search.matches(p, marks, columns, self.process_group.as_deref()),
        )
    }
}

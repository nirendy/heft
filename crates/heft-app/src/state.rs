use crate::scan::ActiveScan;
use heft_core::cleanable::CleanableFinding;
use heft_core::dupes::DuplicateReport;
use heft_core::resources::{ProcessInfo, TelemetryHistory};
use heft_core::safety::SafetyVerdict;
use heft_core::snapshot::{ChangeMetric, ChangeResource, HostSnapshot, SnapshotDiff, SnapshotMeta};
use heft_core::tree::{DiskTree, VirtualNodeId, VirtualTree};
use heft_lenses::{CoverageAudit, LensEngine, LensRoute, ProcessMetric};
use heft_remote::hosts::HostProfile;
use heft_remote::provision::AgentStatus;
use heft_ui::tr;
use heft_ui::{SunburstAnimator, Theme, TreemapAnimator, cr, with_alpha};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceTab {
    #[default]
    Overview,
    Disk,
    Cpu,
    Memory,
    Lenses,
    Settings,
}

impl ResourceTab {
    pub fn default_route(self) -> LensRoute {
        let dimensions = if matches!(self, Self::Cpu | Self::Memory) {
            ["Tool", "Project"]
        } else {
            ["Care", "Material"]
        };
        LensRoute {
            arrange: dimensions.into_iter().map(String::from).collect(),
            filters: BTreeMap::new(),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ResourceTab::Overview => tr!(overview),
            ResourceTab::Disk => tr!(disk),
            ResourceTab::Cpu => tr!(cpu),
            ResourceTab::Memory => tr!(memory),
            ResourceTab::Lenses => tr!(lenses),
            ResourceTab::Settings => tr!(settings),
        }
    }

    pub const ALL: [ResourceTab; 6] = [
        ResourceTab::Overview,
        ResourceTab::Disk,
        ResourceTab::Cpu,
        ResourceTab::Memory,
        ResourceTab::Lenses,
        ResourceTab::Settings,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiskSubPage {
    #[default]
    Explore,
    Cleanup,
    Changes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TelemetrySubPage {
    #[default]
    Live,
    Cleanup,
    Changes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    General,
    Hosts,
    Storage,
    Scanner,
    Telemetry,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 5] = [
        SettingsSection::General,
        SettingsSection::Hosts,
        SettingsSection::Storage,
        SettingsSection::Scanner,
        SettingsSection::Telemetry,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            SettingsSection::General => tr!(general_theme),
            SettingsSection::Hosts => tr!(hosts_ssh),
            SettingsSection::Storage => tr!(storage_snapshots),
            SettingsSection::Scanner => tr!(scanner_safety),
            SettingsSection::Telemetry => tr!(telemetry_alerts),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DragPatternMode {
    #[default]
    ExactPath,
    FolderGlob,
}

impl DragPatternMode {
    pub fn label(&self) -> &'static str {
        match self {
            DragPatternMode::ExactPath => tr!(exact_path),
            DragPatternMode::FolderGlob => tr!(folder_name),
        }
    }
}

#[derive(Debug, Clone)]
pub struct LensDragPayload {
    pub path: String,
    pub collapsed_path: String,
    pub label: String,
    pub bytes: u64,
    pub source_dimension: Option<String>,
}

impl LensDragPayload {
    pub fn pattern_for(&self, mode: DragPatternMode) -> String {
        match mode {
            DragPatternMode::ExactPath => self.collapsed_path.clone(),
            DragPatternMode::FolderGlob => {
                let base = self
                    .path
                    .rsplit('/')
                    .find(|s| !s.is_empty())
                    .unwrap_or(&self.label);
                format!("**/{base}/**")
            }
        }
    }

    pub fn suggested_mark_name(&self) -> String {
        self.path
            .rsplit('/')
            .find(|s| !s.is_empty())
            .unwrap_or(&self.label)
            .to_string()
    }
}

pub fn paint_lens_drag_ghost(ctx: &egui::Context, theme: &Theme) {
    let Some(payload) = egui::DragAndDrop::payload::<LensDragPayload>(ctx) else {
        return;
    };
    let Some(pos) = ctx.pointer_interact_pos() else {
        return;
    };
    egui::Area::new(egui::Id::unique("lens_drag_ghost"))
        .interactable(false)
        .fixed_pos(pos + egui::vec2(14.0, 14.0))
        .order(egui::Order::Tooltip)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(with_alpha(theme.surface, 0.96))
                .stroke(egui::Stroke::new(1.5_f32, theme.accent))
                .corner_radius(cr(8.0))
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("⋮⋮")
                                .size(12.0)
                                .strong()
                                .color(theme.accent),
                        );
                        let prefix = payload
                            .source_dimension
                            .as_deref()
                            .map(|d| format!("[{d}] "))
                            .unwrap_or_default();
                        ui.label(
                            egui::RichText::new(format!(
                                tr!(drop_on_category_fmt),
                                payload.label,
                                heft_core::format::format_bytes(payload.bytes),
                                prefix = prefix
                            ))
                            .size(11.5)
                            .color(theme.text),
                        );
                    });
                });
        });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeViewMode {
    Sunburst,
    Treemap,
    Explorer,
    DeltaList,
    Processes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskViewMode {
    #[default]
    Sunburst,
    Treemap,
    Explorer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessViewMode {
    ByLens,
    ByApp,
    ProcessTree,
    FlatList,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupSubTab {
    Cleanables,
    Duplicates,
    LargeFiles,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteMode {
    Path,
    Lens(LensRoute),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExplorerSort {
    SizeDesc,
    NameAsc,
    ItemsDesc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessSort {
    CpuDesc,
    MemoryDesc,
    PidAsc,
    NameAsc,
}

#[derive(Debug, Clone)]
pub struct PaneState {
    pub host_id: String,
    pub resource_tab: ResourceTab,
    pub disk_sub_page: DiskSubPage,
    pub cpu_sub_page: TelemetrySubPage,
    pub mem_sub_page: TelemetrySubPage,
    pub disk_view_mode: DiskViewMode,
    pub disk_split_enabled: bool,
    pub disk_split_secondary: DiskViewMode,
    pub process_view_mode: ProcessViewMode,
    pub telemetry_split_enabled: bool,
    pub telemetry_split_secondary: ProcessViewMode,
    pub cleanup_tab: CleanupSubTab,
    pub route_mode: RouteMode,
    pub scan_path_input: String,
    pub search_filter: String,
    pub active_saved_view: Option<String>,
    pub virtual_tree: Option<Arc<VirtualTree>>,
    pub tree_version: u64,
    pub current_vid: VirtualNodeId,
    pub nav_back: Vec<VirtualNodeId>,
    pub nav_forward: Vec<VirtualNodeId>,
    pub selected_vid: Option<VirtualNodeId>,
    pub hovered_vid: Option<VirtualNodeId>,
    pub hovered_sunburst_key: Option<u64>,
    pub treemap_focus_idx: usize,
    pub explorer_sort: ExplorerSort,
    pub expanded_addresses: HashSet<String>,
    pub focus_search_requested: bool,
    pub process_sort: ProcessSort,
    pub selected_pid: Option<u32>,
    pub hide_protected_processes: bool,
    pub scrubbed_sample_idx: Option<usize>,
    pub sunburst_anim: SunburstAnimator,
    pub treemap_anim: TreemapAnimator,
    pub split_sunburst_anim: SunburstAnimator,
    pub split_treemap_anim: TreemapAnimator,
    pub proc_lens_tree: Option<Arc<VirtualTree>>,
    pub proc_tree_version: u64,
    pub proc_lens_vid: VirtualNodeId,
    pub proc_sunburst_anim: SunburstAnimator,
    pub proc_treemap_anim: TreemapAnimator,
    pub split_proc_sunburst_anim: SunburstAnimator,
    pub split_proc_treemap_anim: TreemapAnimator,
    pub proc_lens_use_treemap: bool,
}

impl PaneState {
    fn from_host_parts(host_id: String, scan_path_input: String) -> Self {
        Self {
            host_id,
            resource_tab: ResourceTab::Overview,
            disk_sub_page: DiskSubPage::Explore,
            cpu_sub_page: TelemetrySubPage::Live,
            mem_sub_page: TelemetrySubPage::Live,
            disk_view_mode: DiskViewMode::Sunburst,
            disk_split_enabled: false,
            disk_split_secondary: DiskViewMode::Treemap,
            process_view_mode: ProcessViewMode::ByLens,
            telemetry_split_enabled: false,
            telemetry_split_secondary: ProcessViewMode::FlatList,
            cleanup_tab: CleanupSubTab::Cleanables,
            route_mode: RouteMode::Path,
            scan_path_input,
            search_filter: String::new(),
            active_saved_view: None,
            virtual_tree: None,
            tree_version: 0,
            current_vid: 0,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            selected_vid: None,
            hovered_vid: None,
            hovered_sunburst_key: None,
            treemap_focus_idx: 0,
            explorer_sort: ExplorerSort::SizeDesc,
            expanded_addresses: HashSet::new(),
            focus_search_requested: false,
            process_sort: ProcessSort::CpuDesc,
            selected_pid: None,
            hide_protected_processes: true,
            scrubbed_sample_idx: None,
            sunburst_anim: SunburstAnimator::default(),
            treemap_anim: TreemapAnimator::default(),
            split_sunburst_anim: SunburstAnimator::default(),
            split_treemap_anim: TreemapAnimator::default(),
            proc_lens_tree: None,
            proc_tree_version: 0,
            proc_lens_vid: 0,
            proc_sunburst_anim: SunburstAnimator::default(),
            proc_treemap_anim: TreemapAnimator::default(),
            split_proc_sunburst_anim: SunburstAnimator::default(),
            split_proc_treemap_anim: TreemapAnimator::default(),
            proc_lens_use_treemap: false,
        }
    }

    pub fn placeholder() -> Self {
        Self::from_host_parts(String::new(), String::new())
    }

    pub fn new(host: &HostProfile) -> Self {
        Self::from_host_parts(host.id.clone(), host.default_scan_path())
    }

    pub fn is_in_changes(&self) -> bool {
        (self.resource_tab == ResourceTab::Disk && self.disk_sub_page == DiskSubPage::Changes)
            || (self.resource_tab == ResourceTab::Cpu
                && self.cpu_sub_page == TelemetrySubPage::Changes)
            || (self.resource_tab == ResourceTab::Memory
                && self.mem_sub_page == TelemetrySubPage::Changes)
    }

    pub fn toggle_disk_split(&mut self) {
        self.disk_split_enabled = !self.disk_split_enabled;
        if self.disk_split_enabled && self.disk_split_secondary == self.disk_view_mode {
            self.disk_split_secondary = match self.disk_view_mode {
                DiskViewMode::Sunburst => DiskViewMode::Treemap,
                DiskViewMode::Treemap => DiskViewMode::Explorer,
                DiskViewMode::Explorer => DiskViewMode::Sunburst,
            };
        }
    }

    pub fn toggle_telemetry_split(&mut self) {
        self.telemetry_split_enabled = !self.telemetry_split_enabled;
        if self.telemetry_split_enabled && self.telemetry_split_secondary == self.process_view_mode
        {
            self.telemetry_split_secondary = match self.process_view_mode {
                ProcessViewMode::ByLens => ProcessViewMode::FlatList,
                _ => ProcessViewMode::ByLens,
            };
        }
    }

    pub fn navigate_to(&mut self, vid: VirtualNodeId) {
        if self.current_vid != vid {
            self.nav_back.push(self.current_vid);
            self.nav_forward.clear();
            self.current_vid = vid;
            self.selected_vid = Some(vid);
            self.treemap_focus_idx = 0;
        }
    }

    pub fn go_back(&mut self) {
        if let Some(prev) = self.nav_back.pop() {
            self.nav_forward.push(self.current_vid);
            self.current_vid = prev;
            self.selected_vid = Some(prev);
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(next) = self.nav_forward.pop() {
            self.nav_back.push(self.current_vid);
            self.current_vid = next;
            self.selected_vid = Some(next);
        }
    }
}

pub struct HostRuntimeState {
    pub profile: HostProfile,
    pub disk_tree: Option<Arc<DiskTree>>,
    live_tree: bool,
    pub scan_used_agent: bool,
    pub scan: ActiveScan,
    pub telemetry_history: TelemetryHistory,
    pub telemetry_used_agent: bool,
    pub cleanables: Vec<CleanableFinding>,
    pub dupes: Option<DuplicateReport>,
    pub dupe_scanning: bool,
    pub audit: Option<CoverageAudit>,
    pub agent_status: AgentStatus,
    pub last_error: Option<String>,
}

impl HostRuntimeState {
    pub fn live_disk(&self) -> Option<&Arc<DiskTree>> {
        self.disk_tree
            .as_ref()
            .filter(|_| self.live_tree && !self.scan.running())
    }

    pub fn preview(&mut self, tree: Arc<DiskTree>) {
        self.live_tree = false;
        self.disk_tree = Some(tree);
        self.cleanables.clear();
        self.audit = None;
    }

    pub fn inspect_saved(&mut self, host_id: &str, tree: &DiskTree) -> bool {
        if self.profile.id != host_id {
            return false;
        }
        self.scan.cancel();
        self.preview(Arc::new(tree.clone()));
        true
    }

    pub fn complete_scan(
        &mut self,
        ticket: &Arc<heft_scanner::disk::ScanProgress>,
        tree: Arc<DiskTree>,
    ) -> bool {
        if !self.scan.finish(ticket) {
            return false;
        }
        self.disk_tree = Some(tree);
        self.live_tree = true;
        true
    }

    pub fn new(profile: HostProfile) -> Self {
        let agent_status = if profile.is_remote() {
            AgentStatus::Unknown
        } else {
            AgentStatus::Ready("local".into())
        };
        Self {
            profile,
            disk_tree: None,
            live_tree: false,
            scan_used_agent: true,
            scan: ActiveScan::default(),
            telemetry_history: TelemetryHistory::new(300),
            telemetry_used_agent: true,
            cleanables: Vec::new(),
            dupes: None,
            dupe_scanning: false,
            audit: None,
            agent_status,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CollectorItem {
    pub host_id: String,
    pub path: String,
    pub bytes: u64,
    pub safety: SafetyVerdict,
}

#[derive(Debug, Clone)]
pub struct ToastMessage {
    pub text: String,
    pub is_error: bool,
    pub created_at: std::time::Instant,
}

#[derive(Debug, Clone, Default)]
pub struct AddSshModal {
    pub open: bool,
    pub label: String,
    pub target: String,
    pub user: String,
    pub port: String,
    pub default_path: String,
}

#[derive(Debug, Clone)]
pub struct ConfirmDeleteModal {
    pub host_id: String,
    pub mode: heft_core::action::RemovalMode,
    pub items: Vec<CollectorItem>,
}

#[derive(Debug, Clone)]
pub struct ConfirmKillModal {
    pub host_id: String,
    pub target: heft_core::action::ProcessTarget,
    pub signal: heft_core::action::ProcessSignal,
    pub safety: SafetyVerdict,
}

#[derive(Debug, Clone, Default)]
pub struct CommandPaletteState {
    pub open: bool,
    pub query: String,
    pub selected_idx: usize,
}

#[derive(Debug, Clone, Default)]
pub struct SaveSnapshotModal {
    pub open: bool,
    pub label: String,
    pub include_disk: bool,
    pub include_cpu: bool,
    pub include_memory: bool,
}

#[derive(Debug, Clone, Default)]
pub struct NewDimensionModal {
    pub open: bool,
    pub name: String,
    pub question: String,
}

#[derive(Debug, Clone, Default)]
pub struct AddRuleModal {
    pub open: bool,
    pub dimension_idx: usize,
    pub mark: String,
    pub pattern: String,
    pub is_each: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AddExclusionModal {
    pub open: bool,
    pub pattern: String,
}

#[derive(Debug, Clone, Default)]
pub struct LensStudioState {
    pub selected_dim_idx: usize,
    pub test_path_input: String,
    pub save_view_name: String,
    pub drag_pattern_mode: DragPatternMode,
    pub dirty: bool,
}

#[derive(Debug, Clone)]
pub struct ChangeModeState {
    pub snapshots: Vec<SnapshotMeta>,
    pub baseline_id: Option<String>,
    pub target_id: Option<String>,
    pub live_host_id: String,
    pub baseline_snapshot: Option<Arc<HostSnapshot>>,
    pub target_snapshot: Option<Arc<HostSnapshot>>,
    pub diff: Option<Arc<SnapshotDiff>>,
    pub resource: ChangeResource,
    pub metric: ChangeMetric,
    pub view_mode: ChangeViewMode,
    pub split_enabled: bool,
    pub split_secondary: ChangeViewMode,
    pub route_mode: RouteMode,
    pub diff_vtree: Option<Arc<VirtualTree>>,
    pub tree_version: u64,
    pub current_vid: VirtualNodeId,
    pub nav_back: Vec<VirtualNodeId>,
    pub nav_forward: Vec<VirtualNodeId>,
    pub selected_vid: Option<VirtualNodeId>,
    pub hovered_vid: Option<VirtualNodeId>,
    pub hovered_sunburst_key: Option<u64>,
    pub treemap_focus_idx: usize,
    pub explorer_sort: ExplorerSort,
    pub expanded_addresses: HashSet<String>,
    pub sunburst_anim: SunburstAnimator,
    pub treemap_anim: TreemapAnimator,
    pub split_sunburst_anim: SunburstAnimator,
    pub split_treemap_anim: TreemapAnimator,
    pub search_filter: String,
    pub focus_search_requested: bool,
    pub show_manager: bool,
    pub rename_target_id: Option<String>,
    pub rename_input: String,
    pub is_computing_diff: bool,
    pub is_saving_snapshot: bool,
    pub last_diff_pair: Option<(String, String)>,
}

impl Default for ChangeModeState {
    fn default() -> Self {
        Self {
            snapshots: Vec::new(),
            baseline_id: None,
            target_id: None,
            live_host_id: "local".to_string(),
            baseline_snapshot: None,
            target_snapshot: None,
            diff: None,
            resource: ChangeResource::Disk,
            metric: ChangeMetric::Growth,
            view_mode: ChangeViewMode::Sunburst,
            split_enabled: false,
            split_secondary: ChangeViewMode::DeltaList,
            route_mode: RouteMode::Path,
            diff_vtree: None,
            tree_version: 0,
            current_vid: 0,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            selected_vid: None,
            hovered_vid: None,
            hovered_sunburst_key: None,
            treemap_focus_idx: 0,
            explorer_sort: ExplorerSort::SizeDesc,
            expanded_addresses: HashSet::new(),
            sunburst_anim: SunburstAnimator::default(),
            treemap_anim: TreemapAnimator::default(),
            split_sunburst_anim: SunburstAnimator::default(),
            split_treemap_anim: TreemapAnimator::default(),
            search_filter: String::new(),
            focus_search_requested: false,
            show_manager: false,
            rename_target_id: None,
            rename_input: String::new(),
            is_computing_diff: false,
            is_saving_snapshot: false,
            last_diff_pair: None,
        }
    }
}

impl ChangeModeState {
    pub fn toggle_split(&mut self) {
        self.split_enabled = !self.split_enabled;
        if self.split_enabled {
            let invalid = self.split_secondary == self.view_mode
                || (self.split_secondary == ChangeViewMode::DeltaList
                    && self.resource != ChangeResource::Disk);
            if invalid {
                self.split_secondary = match self.resource {
                    ChangeResource::Disk => match self.view_mode {
                        ChangeViewMode::Sunburst => ChangeViewMode::DeltaList,
                        _ => ChangeViewMode::Sunburst,
                    },
                    ChangeResource::Cpu | ChangeResource::Memory => match self.view_mode {
                        ChangeViewMode::Sunburst => ChangeViewMode::Processes,
                        _ => ChangeViewMode::Sunburst,
                    },
                };
            }
        }
    }
}

pub fn rebuild_diff_vtree(change: &mut ChangeModeState, engine: &LensEngine) {
    let Some(diff) = change.diff.as_ref() else {
        change.diff_vtree = None;
        return;
    };
    let prev_addr = change
        .diff_vtree
        .as_ref()
        .and_then(|vt| vt.get(change.current_vid))
        .map(|n| n.address.clone());

    let vtree = match change.resource {
        ChangeResource::Disk => match &change.route_mode {
            RouteMode::Path => VirtualTree::from_diff(diff, change.metric, 8),
            RouteMode::Lens(route) => engine.project_diff(diff, route, change.metric, 10),
        },
        ChangeResource::Cpu | ChangeResource::Memory => {
            let pm = if change.resource == ChangeResource::Cpu {
                ProcessMetric::Cpu
            } else {
                ProcessMetric::Memory
            };
            match &change.route_mode {
                RouteMode::Path => {
                    VirtualTree::from_process_diff(diff, change.resource, change.metric)
                }
                RouteMode::Lens(route) => {
                    engine.project_process_diff(diff, route, pm, change.metric)
                }
            }
        }
    };
    let restored_vid = prev_addr
        .as_deref()
        .and_then(|addr| vtree.find_by_address(addr))
        .unwrap_or(0);
    change.diff_vtree = Some(Arc::new(vtree));
    change.tree_version = change.tree_version.wrapping_add(1);
    change.current_vid = restored_vid;
    change.nav_back.clear();
    change.nav_forward.clear();
    change.selected_vid = Some(restored_vid);
    change.treemap_focus_idx = 0;
}

pub fn rebuild_pane_disk_tree(pane: &mut PaneState, disk_tree: &DiskTree, engine: &LensEngine) {
    let prev_addr = pane
        .virtual_tree
        .as_ref()
        .and_then(|vt| vt.get(pane.current_vid))
        .map(|n| n.address.clone());
    let vtree = match &pane.route_mode {
        RouteMode::Path => VirtualTree::from_disk_tree(disk_tree, disk_tree.root, 8),
        RouteMode::Lens(route) => engine.project_disk(disk_tree, route, 12),
    };
    let restored_vid = prev_addr
        .as_deref()
        .and_then(|addr| vtree.find_by_address(addr))
        .unwrap_or(0);
    pane.virtual_tree = Some(Arc::new(vtree));
    pane.tree_version = pane.tree_version.wrapping_add(1);
    pane.current_vid = restored_vid;
    pane.nav_back.clear();
    pane.nav_forward.clear();
    pane.selected_vid = Some(restored_vid);
    pane.treemap_focus_idx = 0;
}

pub fn ensure_node_expanded_from_disk(
    pane: &mut PaneState,
    vid: VirtualNodeId,
    disk_tree: Option<&Arc<DiskTree>>,
) {
    let Some(disk_tree) = disk_tree else {
        return;
    };
    let Some(ref mut vtree_arc) = pane.virtual_tree else {
        return;
    };
    let needs_expand = vtree_arc
        .get(vid)
        .is_some_and(|n| n.children.is_empty() && n.has_more_children);
    if !needs_expand {
        return;
    }
    let vtree_mut = Arc::make_mut(vtree_arc);
    if vtree_mut.expand_from_disk_tree(vid, disk_tree, 3) {
        pane.tree_version = pane.tree_version.wrapping_add(1);
    }
}

pub fn rebuild_pane_process_tree(
    pane: &mut PaneState,
    processes: &[ProcessInfo],
    engine: &LensEngine,
    metric: ProcessMetric,
) {
    let route = match &pane.route_mode {
        RouteMode::Lens(r) => r.clone(),
        RouteMode::Path => ResourceTab::Cpu.default_route(),
    };
    let vtree = engine.project_processes(processes, &route, metric);
    let keep_vid = if pane.proc_lens_vid < vtree.nodes.len() {
        pane.proc_lens_vid
    } else {
        0
    };
    pane.proc_lens_tree = Some(Arc::new(vtree));
    pane.proc_tree_version = pane.proc_tree_version.wrapping_add(1);
    pane.proc_lens_vid = keep_vid;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inspection_never_becomes_live_evidence() {
        let mut host = HostRuntimeState::new(HostProfile::local());
        let ticket = host.scan.start();
        let tree = Arc::new(DiskTree::new("/demo"));
        assert!(!host.inspect_saved("another-host", &tree));
        assert!(host.scan.accepts(&ticket));
        assert!(host.complete_scan(&ticket, tree.clone()));
        assert!(host.live_disk().is_some());
        assert!(host.inspect_saved("local", &tree));
        assert!(host.live_disk().is_none());
        assert!(!host.complete_scan(&ticket, tree.clone()));
        let next = host.scan.start();
        host.preview(tree.clone());
        assert!(host.live_disk().is_none());
        assert!(host.complete_scan(&next, tree));
        assert!(host.live_disk().is_some());
    }
}

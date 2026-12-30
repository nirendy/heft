mod processes;

use crate::activity_bar::ShownUse;
use crate::process_rows::{ProcessColumn, ProcessRows, ProcessSort, RowKey};
use heft_application::ScanState;
use heft_core::{HostId, Resource};
use processes::ProcessChart;

use heft_core::dupes::DuplicateReport;
use heft_core::resources::TelemetryHistory;
use heft_core::safety::SafetyVerdict;
use heft_core::snapshot::SnapshotMeta;
use heft_core::tree::{DiskTree, NodeId};
use heft_lenses::{LensConfig, LensEngine, LensRoute};
use heft_remote::AgentStatus;
use heft_remote::HostProfile;
use heft_ui::meters::{Machine, Panel, SharedLenses};
use heft_ui::tr;
use heft_ui::visualization::{SunburstAnimator, TreemapAnimator};
use heft_ui::{Theme, cr, with_alpha};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};

const LARGE_FILES: usize = 100;
pub const PALETTE_ROWS: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceTab {
    #[default]
    Overview,
    HostDashboard,
    Disk,
    Cpu,
    Memory,
    Network,
    Lenses,
    Settings,
}

impl ResourceTab {
    pub fn default_groups(self, lenses: &LensConfig) -> Vec<String> {
        let Some(resource) = self.resource() else {
            return Vec::new();
        };
        let mut views = lenses.views.iter().filter(|v| v.resource == resource);
        let saved = views.find(|view| !view.route.arrange.is_empty());
        let first = || lenses.dimensions_for(resource).next();
        saved.map_or_else(
            || {
                first()
                    .map(|dim| dim.dimension.clone())
                    .into_iter()
                    .collect()
            },
            |view| view.route.arrange.clone(),
        )
    }

    pub fn label(&self) -> &'static str {
        match self {
            ResourceTab::Overview => tr!(overview),
            ResourceTab::HostDashboard => tr!(dashboard),
            ResourceTab::Disk => tr!(disk),
            ResourceTab::Cpu => tr!(cpu),
            ResourceTab::Memory => tr!(memory),
            ResourceTab::Network => tr!(network),
            ResourceTab::Lenses => tr!(lenses),
            ResourceTab::Settings => tr!(settings),
        }
    }

    pub fn resource(self) -> Option<Resource> {
        match self {
            Self::Disk => Some(Resource::Disk),
            Self::Cpu => Some(Resource::Cpu),
            Self::Memory => Some(Resource::Memory),
            Self::Network => Some(Resource::Network),
            Self::Overview | Self::HostDashboard | Self::Lenses | Self::Settings => None,
        }
    }

    pub fn process_resource(self) -> Option<Resource> {
        self.resource()
            .filter(|&resource| resource != Resource::Disk)
    }

    pub const ALL: [ResourceTab; 7] = [
        ResourceTab::Overview,
        ResourceTab::Disk,
        ResourceTab::Cpu,
        ResourceTab::Memory,
        ResourceTab::Network,
        ResourceTab::Lenses,
        ResourceTab::Settings,
    ];
}

impl From<Resource> for ResourceTab {
    fn from(resource: Resource) -> Self {
        match resource {
            Resource::Disk => Self::Disk,
            Resource::Cpu => Self::Cpu,
            Resource::Memory => Self::Memory,
            Resource::Network => Self::Network,
        }
    }
}

pub fn incompatible_route_dimensions(
    route: &LensRoute,
    cfg: &LensConfig,
    resource: Resource,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for dim in route.arrange.iter().chain(route.filters.keys()) {
        let applies = cfg
            .dimensions
            .iter()
            .find(|d| &d.dimension == dim)
            .is_some_and(|d| {
                d.policy.resources.is_empty() || d.policy.resources.contains(&resource)
            });
        if !applies && !out.contains(dim) {
            out.push(dim.clone());
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResourcePage {
    #[default]
    Live,
    Cleanup,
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

pub fn drag_handle(theme: &Theme) -> egui::RichText {
    let handle = egui::RichText::new("⋮⋮").size(12.0);
    handle.strong().color(theme.accent)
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
                        ui.label(drag_handle(theme));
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiskViewMode {
    #[serde(alias = "explorer")]
    List,
    #[default]
    Sunburst,
    Treemap,
}
impl DiskViewMode {
    pub const ALL: [Self; 3] = [Self::List, Self::Sunburst, Self::Treemap];

    pub fn label(self) -> &'static str {
        match self {
            Self::List => tr!(list),
            Self::Sunburst => tr!(sunburst),
            Self::Treemap => tr!(treemap),
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::List => Self::Sunburst,
            Self::Sunburst => Self::Treemap,
            Self::Treemap => Self::List,
        }
    }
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

#[derive(Debug, Clone, Default)]
pub struct LargeFiles {
    tree: Weak<DiskTree>,
    files: Vec<(NodeId, String, u64)>,
}

impl LargeFiles {
    pub fn of(&mut self, tree: &Arc<DiskTree>) -> &[(NodeId, String, u64)] {
        let current = Arc::downgrade(tree);
        if !self.tree.ptr_eq(&current) {
            self.tree = current;
            self.files = tree.largest_files(LARGE_FILES);
        }
        &self.files
    }
}

#[derive(Debug, Clone)]
struct Grouping {
    route: LensRoute,
    search_filter: String,
    process_group: Option<String>,
    saved_view: Option<String>,
    process_view_mode: ProcessViewMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewPanel {
    DiskList,
    DiskChart,
    ProcessTable(usize),
    ProcessChart(usize),
    ProcessGroups,
}

#[derive(Debug, Clone)]
pub struct PaneState {
    pub host_id: HostId,
    pub resource_tab: ResourceTab,
    pub shown_device: Option<Panel>,
    pub scroll_to_device: bool,
    last_resource: Option<Resource>,
    groupings: BTreeMap<Resource, Grouping>,
    pages: BTreeMap<Resource, ResourcePage>,
    pub disk_view_mode: DiskViewMode,
    pub list_beside_chart: bool,
    pub chart_share: f32,
    pub process_view_mode: ProcessViewMode,
    pub telemetry_split_enabled: bool,
    pub telemetry_split_secondary: ProcessViewMode,
    pub cleanup_tab: CleanupSubTab,
    pub large_files: LargeFiles,
    pub route: LensRoute,
    pub search_filter: String,
    pub active_saved_view: Option<String>,
    active_panel: Option<ViewPanel>,
    pub takes_keys: bool,
    pub focus_search_requested: bool,
    pub process_sort: BTreeMap<Resource, ProcessSort>,
    pub process_rows: [ProcessRows; 2],
    pub order_held_until: Option<std::time::Instant>,
    pub selected_row: Option<RowKey>,
    pub reveal_selection: bool,
    pub process_group: Option<String>,
    pub hide_protected_processes: bool,
    pub change_sort: ProcessSort,
    pub shown_use: Option<ShownUse>,
    process_chart: Option<ProcessChart>,
    pub sunburst_anim: SunburstAnimator,
    pub treemap_anim: TreemapAnimator,
    pub proc_tree_version: u64,
    pub proc_sunburst_anim: [SunburstAnimator; 2],
    pub proc_treemap_anim: [TreemapAnimator; 2],
    pub proc_lens_use_treemap: bool,
}

impl PaneState {
    pub fn focus_visible(&mut self, default: ViewPanel, other: Option<ViewPanel>) {
        if !self
            .active_panel
            .is_some_and(|panel| panel == default || Some(panel) == other)
        {
            self.active_panel = Some(default);
        }
    }

    pub fn panel_takes_keys(&mut self, ui: &egui::Ui, panel: ViewPanel) -> bool {
        let rect = ui.available_rect_before_wrap();
        if ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(rect) {
            self.active_panel = Some(panel);
        }
        self.takes_keys && self.active_panel == Some(panel) && ui.is_rect_visible(rect)
    }

    pub fn can_split(&self) -> bool {
        self.disk_view_mode != DiskViewMode::List
    }

    pub fn has_inspector(&self) -> bool {
        match self.resource_tab.resource() {
            Some(Resource::Disk) => self.is_browsing(),
            resource => resource.is_some(),
        }
    }

    pub fn is_browsing(&self) -> bool {
        self.resource_tab == ResourceTab::Disk && self.page(Resource::Disk) == ResourcePage::Live
    }

    fn for_host(host_id: HostId) -> Self {
        Self {
            host_id,
            resource_tab: ResourceTab::Overview,
            shown_device: None,
            scroll_to_device: false,
            last_resource: None,
            groupings: BTreeMap::new(),
            pages: BTreeMap::new(),
            disk_view_mode: DiskViewMode::default(),
            list_beside_chart: true,
            chart_share: 0.38,
            process_view_mode: ProcessViewMode::FlatList,
            telemetry_split_enabled: false,
            telemetry_split_secondary: ProcessViewMode::ByLens,
            cleanup_tab: CleanupSubTab::Cleanables,
            large_files: LargeFiles::default(),
            route: LensRoute::default(),
            search_filter: String::new(),
            active_saved_view: None,
            active_panel: None,
            takes_keys: false,
            focus_search_requested: false,
            process_sort: BTreeMap::new(),
            process_rows: Default::default(),
            order_held_until: None,
            selected_row: None,
            reveal_selection: false,
            process_group: None,
            hide_protected_processes: true,
            change_sort: ProcessSort::by(ProcessColumn::Trend),
            shown_use: None,
            process_chart: None,
            sunburst_anim: SunburstAnimator::default(),
            treemap_anim: TreemapAnimator::default(),
            proc_tree_version: 0,
            proc_sunburst_anim: Default::default(),
            proc_treemap_anim: Default::default(),
            proc_lens_use_treemap: false,
        }
    }

    pub fn placeholder() -> Self {
        Self::for_host(HostId::LOCAL)
    }

    pub fn new(host: &HostProfile) -> Self {
        Self::for_host(host.id.clone())
    }

    pub fn refresh_saved_view(&mut self, previous: &LensConfig, cfg: &LensConfig) {
        for (resource, kept) in &mut self.groupings {
            let route = |lenses: &LensConfig, name: &str| {
                let view = lenses.view_of(*resource, name)?;
                Some(view.route.clone())
            };
            let same = |name: &String| route(previous, name) == route(cfg, name);
            kept.saved_view = kept.saved_view.take().filter(same);
        }
        let Some((name, resource)) = self.active_saved_view.as_deref().zip(self.last_resource)
        else {
            return;
        };
        match (
            previous.view_of(resource, name),
            cfg.view_of(resource, name),
        ) {
            (Some(old), Some(new)) => {
                if self.route == old.route && old.route != new.route {
                    self.route = new.route.clone();
                    self.show_route();
                }
            }
            _ => self.active_saved_view = None,
        }
    }

    pub fn drop_lens(&mut self, lens: &str) {
        self.route.arrange.retain(|used| used != lens);
        self.route.filters.remove(lens);
        for kept in self.groupings.values_mut() {
            kept.route.arrange.retain(|used| used != lens);
            kept.route.filters.remove(lens);
        }
        self.show_route();
    }

    pub fn show_route(&mut self) {
        self.process_group = None;
        if !self.route.arrange.is_empty() {
            if !self.shows_groups() {
                self.process_view_mode = ProcessViewMode::ByLens;
            }
        } else if self.process_view_mode == ProcessViewMode::ByLens {
            self.process_view_mode = ProcessViewMode::FlatList;
        }
    }

    pub fn regroup(&mut self) {
        let shows_processes = self.resource_tab.process_resource().is_some();
        if shows_processes && self.route.arrange.is_empty() && self.splits_groups() {
            self.telemetry_split_secondary = match self.process_view_mode {
                ProcessViewMode::ByApp => ProcessViewMode::FlatList,
                _ => ProcessViewMode::ByApp,
            };
        }
        if self.route.is_empty() {
            self.active_saved_view = None;
        }
        self.show_route();
    }

    fn splits_groups(&self) -> bool {
        self.telemetry_split_enabled && self.telemetry_split_secondary == ProcessViewMode::ByLens
    }

    pub fn shows_groups(&self) -> bool {
        self.process_view_mode == ProcessViewMode::ByLens || self.splits_groups()
    }

    pub fn shown_route(&self, lenses: &LensConfig) -> LensRoute {
        let mut route = self.route.clone();
        let shows_processes = self.resource_tab.process_resource().is_some();
        if shows_processes && self.shows_groups() && route.arrange.is_empty() {
            route.arrange = self.resource_tab.default_groups(lenses);
        }
        route
    }

    pub fn page(&self, resource: Resource) -> ResourcePage {
        self.pages.get(&resource).copied().unwrap_or_default()
    }

    pub fn set_page(&mut self, resource: Resource, page: ResourcePage) {
        self.pages.insert(resource, page);
    }

    pub fn open(&mut self, resource: Resource, page: ResourcePage, lenses: &LensConfig) {
        self.switch_resource(resource.into(), lenses);
        self.set_page(resource, page);
    }

    fn compares(&self) -> bool {
        let shown = self.shown_use.as_ref();
        shown.is_some_and(|shown| shown.usual.is_some())
    }

    pub fn sort_by(&mut self, resource: Resource, sort: ProcessSort) {
        if self.compares() {
            self.change_sort = sort;
        } else {
            self.process_sort.insert(resource, sort);
        }
    }

    pub fn sorted_by(&self, resource: Resource) -> ProcessSort {
        if self.compares() {
            return self.change_sort;
        }
        let default = ProcessSort::by(ProcessColumn::Amount(resource));
        self.process_sort.get(&resource).copied().unwrap_or(default)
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

    pub fn switch_resource(&mut self, tab: ResourceTab, lenses: &LensConfig) {
        self.resource_tab = tab;
        let Some(resource) = tab.resource() else {
            return;
        };
        let last = self.last_resource.replace(resource);
        let Some(last) = last.filter(|&last| last != resource) else {
            return;
        };
        let left = Grouping {
            route: std::mem::take(&mut self.route),
            search_filter: std::mem::take(&mut self.search_filter),
            process_group: self.process_group.take(),
            saved_view: self.active_saved_view.take(),
            process_view_mode: self.process_view_mode,
        };
        if let Some(kept) = self.groupings.remove(&resource) {
            self.route = kept.route;
            self.search_filter = kept.search_filter;
            self.process_group = kept.process_group;
            self.active_saved_view = kept.saved_view;
            self.process_view_mode = kept.process_view_mode;
        } else {
            self.route.arrange = left.route.arrange.clone();
            self.route.arrange.retain(|name| {
                lenses
                    .dimensions_for(resource)
                    .any(|d| d.dimension == *name)
            });
            self.show_route();
        }
        self.groupings.insert(last, left);
    }
}

pub struct HostRuntimeState {
    pub profile: HostProfile,
    pub scan: ScanState,
    pub telemetry_history: TelemetryHistory,
    pub telemetry_used_agent: bool,
    pub dupes: Option<DuplicateReport>,
    pub dupe_scanning: bool,
    pub agent_status: AgentStatus,
    pub last_error: Option<String>,
    pub saved_disk_requested: bool,
    pub lenses: Option<Arc<LensEngine>>,
}

pub fn machines_in(
    order: &[HostId],
    hosts: &HashMap<HostId, HostRuntimeState>,
    lenses: impl Fn(&HostId) -> Option<SharedLenses>,
) -> Vec<Machine> {
    let named = |id: &HostId| {
        Some(Machine {
            id: id.clone(),
            label: hosts.get(id)?.profile.label.clone(),
            lenses: lenses(id),
        })
    };
    order.iter().filter_map(named).collect()
}

pub fn latest_disk_snapshot<'a>(
    snapshots: &'a [SnapshotMeta],
    host_id: &HostId,
) -> Option<&'a SnapshotMeta> {
    snapshots
        .iter()
        .filter(|m| &m.host_id == host_id && m.includes(Resource::Disk))
        .max_by_key(|m| m.created_at_ms)
}

impl HostRuntimeState {
    pub fn wants_saved_disk(&self) -> bool {
        !self.saved_disk_requested && !self.scan.running() && self.scan.tree().is_none()
    }

    pub fn new(profile: HostProfile) -> Self {
        let agent_status = if profile.is_remote() {
            AgentStatus::Unknown
        } else {
            AgentStatus::Ready("local".into())
        };
        Self {
            scan: ScanState::new(profile.id.clone()),
            profile,
            telemetry_history: TelemetryHistory::new(300),
            telemetry_used_agent: true,
            dupes: None,
            dupe_scanning: false,
            agent_status,
            last_error: None,
            saved_disk_requested: false,
            lenses: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CollectorItem {
    pub identity: heft_core::tree::FileIdentity,
    pub host_id: HostId,
    pub path: String,
    pub bytes: Option<u64>,
    pub hidden_bytes: Option<u64>,
    pub safety: SafetyVerdict,
}

#[derive(Debug, Clone)]
pub struct ToastMessage {
    pub text: String,
    pub is_error: bool,
    pub can_undo: bool,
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
    pub host_id: HostId,
    pub mode: heft_core::action::RemovalMode,
    pub items: Vec<CollectorItem>,
}

#[derive(Debug, Clone)]
pub struct ConfirmKillModal {
    pub host_id: HostId,
    pub target: heft_core::action::ProcessTarget,
    pub signal: heft_core::action::ProcessSignal,
    pub safety: SafetyVerdict,
}

#[derive(Debug, Clone, Default)]
pub struct CommandPaletteState {
    pub open: bool,
    pub query: String,
    pub selected_idx: usize,
    pub found: FoundPaths,
}

#[derive(Debug, Clone, Default)]
pub struct FoundPaths {
    tree: Weak<DiskTree>,
    query: String,
    largest: Vec<(NodeId, String, u64)>,
    total: usize,
}

impl FoundPaths {
    pub fn of(&mut self, tree: &Arc<DiskTree>, query: &str) -> (&[(NodeId, String, u64)], usize) {
        let current = Arc::downgrade(tree);
        if self.query != query || !self.tree.ptr_eq(&current) {
            (self.largest, self.total) = tree.search_paths(query, PALETTE_ROWS);
            self.query = query.to_owned();
            self.tree = current;
        }
        (&self.largest, self.total)
    }
}

#[derive(Debug, Clone, Default)]
pub struct SaveSnapshotModal {
    pub open: bool,
    pub label: String,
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
    pub question_edited: bool,
    pub removal: Option<RulesRemoval>,
}

#[derive(Debug, Clone)]
pub enum RulesRemoval {
    Lens(String),
    Mark { lens: String, mark: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_core::resources::ProcessInfo;
    use heft_core::tree::{DiskTree, VirtualNodeKind};
    use heft_lenses::starter_config;

    const HOME: &str = "/Users/example";

    fn engine() -> LensEngine {
        LensEngine::new(starter_config(HOME)).unwrap()
    }

    fn process(pid: u32, name: &str, exe: &str, cpu: f32) -> ProcessInfo {
        ProcessInfo {
            start_time: None,
            pid,
            ppid: None,
            name: name.into(),
            exe: Some(exe.into()),
            cwd: None,
            cpu_pct: cpu,
            rss_bytes: 1_000_000,
            disk_bytes_per_sec: None,
            footprint_bytes: None,
            status: "Run".into(),
            user: None,
            network: None,
            serves_app: None,
        }
    }

    fn processes(cargo_cpu: f32) -> Vec<ProcessInfo> {
        vec![
            process(1, "zsh", "/bin/zsh", 3.0),
            process(2, "cargo", "/Users/example/.cargo/bin/cargo", cargo_cpu),
            process(3, "node", "/Users/example/.nvm/bin/node", 7.0),
        ]
    }

    fn cpu_pane(engine: &LensEngine) -> PaneState {
        let mut pane = PaneState::placeholder();
        pane.switch_resource(ResourceTab::Cpu, engine.config());
        pane.route.arrange = vec!["Tool".into(), "Project".into()];
        pane.show_route();
        pane
    }

    #[test]
    fn refreshed_cpu_view_keeps_remote_selection_and_follows_group_changes() {
        let engine = engine();
        let mut pane = cpu_pane(&engine);
        pane.host_id = HostId::ssh("box");
        pane.selected_row = Some(RowKey::Process(2));
        let mut previous = engine.into_config();
        let view = previous
            .views
            .iter_mut()
            .find(|view| view.resource == Resource::Cpu)
            .unwrap();
        view.route = pane.route.clone();
        pane.active_saved_view = Some(view.name.clone());
        let mut updated = previous.clone();
        let view = updated
            .views
            .iter_mut()
            .find(|view| view.resource == Resource::Cpu)
            .unwrap();
        view.route.arrange.clear();
        pane.refresh_saved_view(&previous, &updated);
        assert_eq!(pane.process_view_mode, ProcessViewMode::FlatList);
        assert!(pane.route.arrange.is_empty());
        pane.refresh_saved_view(&updated, &previous);
        assert_eq!(pane.process_view_mode, ProcessViewMode::ByLens);
        assert_eq!(pane.host_id, HostId::ssh("box"));
        assert_eq!(pane.selected_pid(), Some(2));
        assert_eq!(pane.resource_tab, ResourceTab::Cpu);
    }

    #[test]
    fn each_page_keeps_its_own_groups_and_layout() {
        let engine = engine();
        let lenses = engine.config();
        let mut pane = PaneState::placeholder();
        pane.switch_resource(ResourceTab::Disk, lenses);
        pane.route.arrange = vec!["Care".into()];
        pane.switch_resource(ResourceTab::Cpu, lenses);
        assert!(pane.route.arrange.is_empty());
        assert_eq!(pane.process_view_mode, ProcessViewMode::FlatList);
        pane.route.arrange = vec!["Tool".into()];
        pane.regroup();
        pane.switch_resource(ResourceTab::Disk, lenses);
        assert_eq!(pane.route.arrange, ["Care"]);
        pane.switch_resource(ResourceTab::Cpu, lenses);
        assert_eq!(pane.route.arrange, ["Tool"]);
        assert_eq!(pane.process_view_mode, ProcessViewMode::ByLens);
    }

    #[test]
    fn opening_a_cpu_group_narrows_only_cpu() {
        let engine = engine();
        let mut pane = cpu_pane(&engine);
        let tree = engine.project_processes(&processes(50.0), &pane.route, Resource::Cpu);
        let rust = tree.nodes.iter().find(|node| node.label == "Rust").unwrap();
        pane.open_process_node(&tree, rust.id, engine.config());
        assert_eq!(pane.route.filters["Tool"].as_deref(), Some("Rust"));
        assert_eq!(pane.route.next_groups().collect::<Vec<_>>(), ["Project"]);
        pane.search_filter = "pid:3".into();
        let filtered = pane.project_processes(&processes(50.0), &engine, Resource::Cpu, &[]);
        assert!(filtered.children_of(filtered.root).is_empty());
        pane.switch_resource(ResourceTab::Memory, engine.config());
        assert!(pane.search_filter.is_empty());
        assert!(pane.route.filters.is_empty());
        pane.switch_resource(ResourceTab::Disk, engine.config());
        assert!(pane.route.filters.is_empty());
        pane.switch_resource(ResourceTab::Cpu, engine.config());
        assert_eq!(pane.route.filters["Tool"].as_deref(), Some("Rust"));
        pane.go_up_processes();
        assert!(pane.route.filters.is_empty());
        let filtered = pane.project_processes(&processes(50.0), &engine, Resource::Cpu, &[]);
        assert_eq!(filtered.nodes[filtered.root].item_count, 1);
    }

    #[test]
    fn process_projection_ignores_disk_only_filters() {
        let engine = engine();
        let mut pane = cpu_pane(&engine);
        pane.route.narrow("Tool", Some("Rust"));
        pane.route.narrow("Care", Some("Regenerable"));
        let tree = pane.project_processes(&processes(50.0), &engine, Resource::Cpu, &[]);
        let shown = tree.nodes.iter().filter_map(|node| match node.kind {
            VirtualNodeKind::Process { pid } => Some(pid),
            _ => None,
        });
        assert_eq!(shown.collect::<Vec<_>>(), [2]);
        assert_eq!(
            incompatible_route_dimensions(&pane.route, engine.config(), Resource::Cpu),
            ["Care"]
        );
    }

    fn meta(id: &str, host: HostId, at: i64, has_disk: bool) -> SnapshotMeta {
        SnapshotMeta {
            id: id.into(),
            host_id: host,
            host_name: "mac".into(),
            root_path: HOME.into(),
            created_at_ms: at,
            label: id.into(),
            total_bytes: 0,
            total_files: 0,
            node_count: 0,
            has_disk,
            has_cpu: !has_disk,
            has_memory: !has_disk,
            has_network: false,
            process_count: 0,
            cpu_pct: None,
            mem_used_bytes: None,
            mem_total_bytes: None,
            swap_used_bytes: None,
            load_avg: None,
            network: None,
            pinned: false,
        }
    }

    #[test]
    fn latest_disk_snapshot_ignores_telemetry_and_other_hosts() {
        let list = vec![
            meta("old", HostId::LOCAL, 1, true),
            meta("tel", HostId::LOCAL, 9, false),
            meta("other", HostId::ssh("box"), 8, true),
            meta("new", HostId::LOCAL, 5, true),
        ];
        let found = latest_disk_snapshot(&list, &HostId::LOCAL).unwrap();
        assert_eq!(found.id, "new");
        assert!(latest_disk_snapshot(&list[1..2], &HostId::LOCAL).is_none());
    }

    #[test]
    fn saved_disk_is_wanted_only_once_and_only_without_evidence() {
        let mut host = HostRuntimeState::new(HostProfile::local());
        assert!(host.wants_saved_disk());
        let snapshot = heft_core::snapshot::HostSnapshot {
            meta: meta("saved", HostId::LOCAL, 1, true),
            disk: Some(DiskTree::new(HOME)),
            telemetry: None,
            telemetry_history: Vec::new(),
        };
        assert!(host.scan.inspect_saved(&snapshot));
        assert!(!host.wants_saved_disk());
        let mut host = HostRuntimeState::new(HostProfile::local());
        host.saved_disk_requested = true;
        assert!(!host.wants_saved_disk());
    }
}

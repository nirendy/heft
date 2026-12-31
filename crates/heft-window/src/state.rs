mod cleanup;
pub use cleanup::CleanupTree;
mod processes;
mod views;
pub use views::Views;

use crate::activity_bar::ShownUse;
use crate::process_rows::{ProcessColumn, ProcessMarks, ProcessRows, ProcessSort, RowKey};
use heft_application::ScanState;
use heft_core::{HostId, Resource};
use processes::ProcessProjection;

use heft_core::dupes::DuplicateReport;
use heft_core::resources::TelemetryHistory;
use heft_core::safety::SafetyVerdict;
use heft_core::snapshot::SnapshotMeta;
use heft_core::tree::{DiskTree, NodeId};
use heft_lenses::{LensConfig, LensEdit, LensEngine, LensRoute};
use heft_remote::AgentStatus;
use heft_remote::HostProfile;
use heft_ui::meters::{Machine, Panel, SharedLenses};
use heft_ui::tr;
use heft_ui::visualization::{SankeyAnimator, SunburstAnimator, TreemapAnimator};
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
    Gpu,
    Battery,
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
            ResourceTab::Gpu => Panel::Gpu.label(),
            ResourceTab::Battery => Panel::Battery.label(),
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
            Self::Overview
            | Self::HostDashboard
            | Self::Gpu
            | Self::Battery
            | Self::Lenses
            | Self::Settings => None,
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

impl From<Panel> for ResourceTab {
    fn from(panel: Panel) -> Self {
        match panel {
            Panel::Of(resource) => resource.into(),
            Panel::Gpu => Self::Gpu,
            Panel::Battery => Self::Battery,
        }
    }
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

#[derive(Debug, Clone)]
pub struct LensDragPayload {
    pub collapsed_path: String,
    pub label: String,
    pub bytes: u64,
}

pub fn drag_handle(theme: &Theme) -> egui::RichText {
    let handle = egui::RichText::new("⋮⋮").size(12.0);
    handle.strong().color(theme.accent)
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
                        ui.label(
                            egui::RichText::new(format!(
                                tr!(drop_on_category_fmt),
                                payload.label,
                                heft_core::format::format_bytes(payload.bytes)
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
    #[serde(alias = "explorer", alias = "list")]
    Tree,
    #[default]
    Sunburst,
    Treemap,
    Sankey,
}
impl DiskViewMode {
    pub const ALL: [Self; 4] = [Self::Tree, Self::Sunburst, Self::Treemap, Self::Sankey];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tree => tr!(table),
            Self::Sunburst => tr!(sunburst),
            Self::Treemap => tr!(treemap),
            Self::Sankey => tr!(sankey),
        }
    }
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
    parents: Vec<RowKey>,
    saved_view: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum ViewPanel {
    #[serde(rename = "Tree")]
    Table,
    Treemap,
    Sunburst,
    Sankey,
}

impl ViewPanel {
    pub const ALL: [Self; 4] = [Self::Table, Self::Treemap, Self::Sunburst, Self::Sankey];
}

#[derive(Debug, Clone)]
pub struct PaneState {
    pub host_id: HostId,
    pub resource_tab: ResourceTab,
    last_resource: Option<Resource>,
    groupings: BTreeMap<Resource, Grouping>,
    pages: BTreeMap<Resource, ResourcePage>,
    pub layouts: BTreeMap<Resource, Views>,
    pub default_disk_view: DiskViewMode,
    pub cleanup_tab: CleanupSubTab,
    pub large_files: LargeFiles,
    pub cleanup_tree: Option<Arc<CleanupTree>>,
    pub cleanup_navigation: cleanup::CleanupNavigation,
    pub cleanup_folders: HashMap<String, bool>,
    pub route: LensRoute,
    pub search_filter: String,
    pub active_saved_view: Option<String>,
    active_panel: Option<ViewPanel>,
    pub takes_keys: bool,
    pub focus_search_requested: bool,
    pub process_sort: BTreeMap<Resource, ProcessSort>,
    pub process_rows: ProcessRows,
    pub order_held_until: Option<std::time::Instant>,
    pub selected_row: Option<RowKey>,
    pub reveal_selection: bool,
    pub process_group: Option<String>,
    process_parents: Vec<RowKey>,
    pub hide_protected_processes: bool,
    pub change_sort: ProcessSort,
    pub shown_use: Option<ShownUse>,
    process_projection: Option<ProcessProjection>,
    process_marks: Option<Arc<ProcessMarks>>,
    pub sunburst_anim: SunburstAnimator,
    pub treemap_anim: TreemapAnimator,
    pub sankey_anim: SankeyAnimator,
    pub proc_tree_version: u64,
    pub proc_sunburst_anim: SunburstAnimator,
    pub proc_treemap_anim: TreemapAnimator,
    pub proc_sankey_anim: SankeyAnimator,
}

impl PaneState {
    pub fn focused(&self, panel: ViewPanel) -> bool {
        self.active_panel == Some(panel)
    }

    pub fn focus_visible(&mut self, visible: &[ViewPanel], cycle: bool) {
        let current = visible
            .iter()
            .position(|panel| Some(*panel) == self.active_panel);
        let index = current.map_or(0, |i| (i + usize::from(cycle)) % visible.len());
        self.active_panel = Some(visible[index]);
    }

    pub fn panel_takes_keys(&mut self, ui: &egui::Ui, panel: ViewPanel) -> bool {
        let rect = ui.available_rect_before_wrap();
        if ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(rect) {
            self.active_panel = Some(panel);
        }
        self.takes_keys && self.focused(panel) && ui.is_rect_visible(rect)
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
            last_resource: None,
            groupings: BTreeMap::new(),
            pages: BTreeMap::new(),
            layouts: BTreeMap::new(),
            default_disk_view: DiskViewMode::default(),
            cleanup_tab: CleanupSubTab::Cleanables,
            large_files: LargeFiles::default(),
            cleanup_tree: None,
            cleanup_navigation: Default::default(),
            cleanup_folders: HashMap::new(),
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
            process_parents: Vec::new(),
            hide_protected_processes: true,
            change_sort: ProcessSort::by(ProcessColumn::Trend),
            shown_use: None,
            process_projection: None,
            process_marks: None,
            sunburst_anim: SunburstAnimator::default(),
            treemap_anim: TreemapAnimator::default(),
            sankey_anim: SankeyAnimator::default(),
            proc_tree_version: 0,
            proc_sunburst_anim: Default::default(),
            proc_treemap_anim: Default::default(),
            proc_sankey_anim: Default::default(),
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
                    self.process_group = None;
                    self.process_parents.clear();
                }
            }
            _ => self.active_saved_view = None,
        }
    }

    pub fn change_routes(&mut self, change: impl Fn(&mut LensRoute)) {
        let kept = self.groupings.values_mut().map(|kept| {
            kept.parents.clear();
            &mut kept.route
        });
        for route in kept.chain([&mut self.route]) {
            change(route);
        }
        self.process_group = None;
        self.process_parents.clear();
    }

    pub fn drop_lens(&mut self, lens: &str) {
        self.change_routes(|route| {
            route.arrange.retain(|used| used != lens);
            route.filters.remove(lens);
        });
    }

    pub fn regroup(&mut self) {
        self.process_parents.clear();
        if self.route.is_empty() {
            self.active_saved_view = None;
        }
        self.process_group = None;
        self.reveal_selected_process();
    }

    fn reveal_selected_process(&mut self) {
        self.reveal_selection = matches!(self.selected_row, Some(RowKey::Process(_)));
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
            parents: std::mem::take(&mut self.process_parents),
            saved_view: self.active_saved_view.take(),
        };
        if let Some(kept) = self.groupings.remove(&resource) {
            self.route = kept.route;
            self.search_filter = kept.search_filter;
            self.process_group = kept.process_group;
            self.process_parents = kept.parents;
            self.active_saved_view = kept.saved_view;
        } else {
            self.route.arrange = left.route.arrange.clone();
            self.route.arrange.retain(|name| {
                lenses
                    .dimensions_for(resource)
                    .any(|d| d.dimension == *name)
            });
            self.process_group = None;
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
    pub removing: bool,
    pub agent_status: AgentStatus,
    pub last_error: Option<String>,
    pub telemetry_failed: bool,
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

pub fn disk_scans_of<'a>(snapshots: &'a [SnapshotMeta], host_id: &HostId) -> Vec<&'a SnapshotMeta> {
    let scans = snapshots.iter();
    let mut scans: Vec<_> = scans
        .filter(|meta| &meta.host_id == host_id && meta.includes(Resource::Disk))
        .collect();
    scans.sort_by_key(|meta| meta.created_at_ms);
    scans
}

pub struct DiskGrowth<'a> {
    pub before: &'a SnapshotMeta,
    pub after: &'a SnapshotMeta,
    pub bytes: i64,
}

pub fn disk_growth<'a>(snapshots: &'a [SnapshotMeta], host_id: &HostId) -> Option<DiskGrowth<'a>> {
    let scans = disk_scans_of(snapshots, host_id);
    let sizes = |scan: &SnapshotMeta| (scan.total_bytes, scan.total_files);
    let newest_first = scans.iter().enumerate().rev();
    let (before, after) = newest_first.into_iter().find_map(|(index, after)| {
        let mut earlier = scans[..index].iter().rev();
        let before = earlier
            .find(|scan| scan.root_path == after.root_path && sizes(scan) != sizes(after))?;
        Some((before, after))
    })?;
    Some(DiskGrowth {
        before,
        after,
        bytes: after.total_bytes.cast_signed() - before.total_bytes.cast_signed(),
    })
}

impl HostRuntimeState {
    pub fn has_lost_contact(&self) -> bool {
        self.telemetry_failed && !self.telemetry_history.is_empty()
    }

    pub fn main_path(&self) -> &str {
        let scanned = self.scan.live_disk();
        scanned.map_or("/", |tree| tree.root_path.as_str())
    }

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
            removing: false,
            agent_status,
            last_error: None,
            telemetry_failed: false,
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
pub struct AddExclusionModal {
    pub open: bool,
    pub pattern: String,
}

#[derive(Debug, Clone, Default)]
pub struct LensStudioState {
    pub selected_dim_idx: usize,
    pub find: String,
    pub open_mark: Option<OpenMark>,
    pub link_draft: String,
    pub draft: Option<LensDraft>,
    pub save_view_name: String,
    pub dirty: bool,
    pub removal: Option<RulesRemoval>,
}

#[derive(Debug, Clone)]
pub struct OpenMark {
    pub name: String,
    pub id: egui::Id,
}

impl OpenMark {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            id: egui::Id::unique(name),
        }
    }
}

#[derive(Debug, Clone)]
pub struct LensDraft {
    pub id: egui::Id,
    pub lens: String,
    pub text: String,
    pub edit: LensEdit,
    pub is_refused: bool,
}

#[derive(Debug, Clone)]
pub enum RulesRemoval {
    Lens(String),
    Mark { lens: String, mark: String },
    Links { lens: String, to: Option<String> },
}

impl RulesRemoval {
    pub fn rename_lens(&mut self, from: &str, to: &str) {
        let (Self::Lens(lens) | Self::Mark { lens, .. } | Self::Links { lens, .. }) = self;
        if lens == from {
            to.clone_into(lens);
        }
    }

    pub fn rename_mark(&mut self, from: &str, to: &str) {
        if let Self::Mark { mark, .. } = self
            && mark == from
        {
            to.clone_into(mark);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_core::resources::{ProcessId, ProcessInfo};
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
        pane.layouts
            .insert(Resource::Cpu, Views::new(DiskViewMode::Sunburst));
        pane
    }

    #[test]
    fn refreshed_cpu_view_keeps_remote_selection_and_follows_group_changes() {
        let engine = engine();
        let mut pane = cpu_pane(&engine);
        pane.host_id = HostId::ssh("box");
        let selected = ProcessId {
            pid: 2,
            start_time: None,
        };
        pane.selected_row = Some(RowKey::Process(selected));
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
        assert!(pane.layouts[&Resource::Cpu].contains(ViewPanel::Sunburst));
        assert!(pane.route.arrange.is_empty());
        pane.refresh_saved_view(&updated, &previous);
        assert!(pane.layouts[&Resource::Cpu].contains(ViewPanel::Sunburst));
        assert_eq!(pane.host_id, HostId::ssh("box"));
        assert_eq!(pane.selected_process(), Some(selected));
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
        assert!(!pane.layouts.contains_key(&Resource::Cpu));
        pane.layouts
            .insert(Resource::Cpu, Views::new(DiskViewMode::Treemap));
        pane.route.arrange = vec!["Tool".into()];
        pane.regroup();
        pane.switch_resource(ResourceTab::Disk, lenses);
        assert_eq!(pane.route.arrange, ["Care"]);
        pane.switch_resource(ResourceTab::Cpu, lenses);
        assert_eq!(pane.route.arrange, ["Tool"]);
        assert!(pane.layouts[&Resource::Cpu].contains(ViewPanel::Treemap));
    }

    #[test]
    fn opening_a_cpu_group_narrows_only_cpu() {
        let engine = engine();
        let mut pane = cpu_pane(&engine);
        let tree = engine.project_processes(&processes(50.0), &pane.route, Resource::Cpu);
        let rust = tree.nodes.iter().find(|node| node.label == "Rust").unwrap();
        pane.open_process_node(&tree, rust.id);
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
            VirtualNodeKind::Process { id } => Some(id.pid),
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
    fn favorites_skip_the_displayed_scan_and_suppress_preview_changes() {
        use crate::time_bar::{ShownTime, TimeBar};
        let old = meta("old", HostId::LOCAL, 1, true);
        let saved = meta("saved", HostId::LOCAL, 5, true);
        let newer = meta("newer", HostId::LOCAL, 9, true);
        let scans = [&old, &saved];
        let mut bar = TimeBar::default();
        bar.compare_favorites(&scans, Some(&saved), false);
        bar.load_favorites = true;
        assert_eq!(bar.scans_to_load(), ["old"]);
        bar.receive(&heft_core::snapshot::HostSnapshot {
            meta: old.clone(),
            disk: Some(DiskTree::new(HOME)),
            telemetry: None,
            telemetry_history: Vec::new(),
        });
        assert!(bar.favorite_baseline().is_some());
        bar.scanned_at = Some(4);
        bar.compare_favorites(&scans, None, true);
        assert!(bar.favorite_baseline().is_none());
        bar.scanned_at = Some(8);
        let scans = [&old, &saved, &newer];
        bar.compare_favorites(&scans, None, false);
        bar.load_favorites = true;
        assert_eq!(bar.scans_to_load(), ["saved"]);
        bar.show(ShownTime::Scan(saved.id.clone()));
        bar.compare_favorites(&scans, None, false);
        bar.load_favorites = true;
        assert_eq!(bar.scans_to_load(), ["old"]);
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

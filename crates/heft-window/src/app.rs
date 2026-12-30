use heft_core::HostId;
use heft_core::resources::TelemetryDetail;
mod actions;
mod activity_bar;
mod agents;
mod browse;
mod dialogs;
mod lens_file;
mod menu_bar;
mod time_bar;
use crate::AttachMenuBar;
use crate::activity_bar::ActivityBar;
use crate::browse::BrowseState;
use crate::settings::{AppSettings, default_settings_path, load_settings, save_settings};
use crate::state::{
    AddExclusionModal, AddRuleModal, AddSshModal, CollectorItem, CommandPaletteState,
    ConfirmDeleteModal, ConfirmKillModal, HostRuntimeState, LensDragPayload, LensStudioState,
    NewDimensionModal, PALETTE_ROWS, PaneState, ResourcePage, ResourceTab, SaveSnapshotModal,
    SettingsSection, ToastMessage, latest_disk_snapshot, paint_lens_drag_ghost,
};
use crate::time_bar::TimeBar;
use crate::undo::UndoHistory;
use crate::views::browse::render_mark_dock;
use crate::views::cleanup::{CleanupAction, CleanupView, render_cleanup_view};
use crate::views::dashboard::render_dashboard;
use crate::views::inspector::render_inspector;
use crate::views::lens_bar::{LensBar, gather_choice};
use crate::views::lenses::{LensesStudioAction, render_lenses_studio};
use crate::views::mark_editor::MarkEditor;
use crate::views::overview::{OverviewAction, OverviewInput, render_overview};
use crate::views::readings::disk_line;
use crate::views::settings::{SettingsAction, SettingsEditor, render_settings_view};
use crate::views::storage::StoragePage;
use crate::views::telemetry::{
    TelemetryAction, render_telemetry_cleanup_view, render_telemetry_view,
};
pub(crate) use actions::AuthorizedAction;
use actions::Shown;
use eframe::egui::{self, Align2, Id, Key, Modifiers, RichText, Stroke, Vec2};
use heft_application::monitor::Ask;
use heft_application::{
    ScanChange, ScanFailure, SnapshotSlot, WorkerCommand, WorkerEvent, WorkerHandle, spawn_worker,
};
use heft_core::action::RemovalMode;
use heft_core::format::{expand_home, format_bytes};
use heft_ui::readings::{disk_alert, low_battery, resource_icon};
use lens_file::LensFile;

use heft_core::Resource;
use heft_core::snapshot::SnapshotMeta;
use heft_lenses::{DimensionDef, LensConfig, LensEngine, LensRoute, LensViewDef, starter_config};
use heft_remote::{AgentStatus, AgentTask};
use heft_remote::{load_hosts_with_discovery, save_custom_hosts};
use heft_ui::meters::{MenuBar, Panel};

use heft_ui::tr;

use heft_ui::{
    IconKind, PillStyle, Theme, ThemeKind, apply_theme, badge, button_info, chip_button,
    configure_fonts, cr, host_page_header, icon_button, notice, page_takes_keys, paint_icon,
    pill_button, pill_choice, selectable_row, show_modal, sidebar_nav_row, theme_for,
    truncate_text, vgradient, with_alpha, with_shortcut,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use std::time::{Duration, Instant};

pub struct HeftApp {
    settings_path: PathBuf,
    settings: AppSettings,
    settings_editor: SettingsEditor,
    lens_file: LensFile,
    lens_cfg: LensConfig,
    engine: Arc<LensEngine>,
    browse: HashMap<HostId, BrowseState>,
    default_favorites: Option<(HostId, Instant, Vec<String>)>,
    path_popup: Option<browse::PathPopup>,
    mark_editor: Option<MarkEditor>,
    hosts_order: Vec<HostId>,
    hosts: HashMap<HostId, HostRuntimeState>,
    expanded_hosts: HashSet<HostId>,
    pane: PaneState,
    collector: Vec<CollectorItem>,
    inspector_choice: Option<bool>,
    worker: WorkerHandle<AuthorizedAction>,
    toasts: Vec<ToastMessage>,
    undo: UndoHistory,
    add_ssh: AddSshModal,
    save_snap_modal: SaveSnapshotModal,
    new_dim_modal: NewDimensionModal,
    add_rule_modal: AddRuleModal,
    add_excl_modal: AddExclusionModal,
    confirm_delete: Option<ConfirmDeleteModal>,
    confirm_kill: Option<ConfirmKillModal>,
    palette: CommandPaletteState,
    studio: LensStudioState,
    snapshots: Vec<SnapshotMeta>,
    auto_disk_snapshot: Option<String>,
    time_bars: HashMap<HostId, TimeBar>,
    activity_bars: HashMap<HostId, ActivityBar>,
    save_after_scan: HashSet<HostId>,
    attach_menu_bar: Option<AttachMenuBar>,
    menu_bar: Option<Box<dyn MenuBar>>,
    menu_lenses: HashMap<HostId, Arc<menu_bar::HostLenses>>,
    window_placed: bool,
    quiet_agents: HashSet<HostId>,
}

const SIDEBAR_WIDTH: f32 = 218.0;
const INSPECTOR_WIDTH: f32 = 275.0;
const NARROWEST_PAGE: f32 = 760.0;
const TOAST_LIFETIME: Duration = Duration::from_secs(5);
const UNDO_TOAST_LIFETIME: Duration = Duration::from_secs(12);

fn page_tabs(
    ui: &mut egui::Ui,
    pane: &mut PaneState,
    resource: Resource,
    (icon, live): (IconKind, &str),
    cleanup: &str,
    theme: &Theme,
) {
    let mut page = pane.page(resource);
    let pages = [
        (ResourcePage::Live, Some(icon), live),
        (ResourcePage::Cleanup, Some(IconKind::Cleanup), cleanup),
    ];
    if pill_choice(ui, &mut page, pages, PillStyle::Subtle, theme) {
        pane.set_page(resource, page);
    }
}

impl HeftApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial_path: Option<PathBuf>,
        attach_menu_bar: Option<AttachMenuBar>,
    ) -> Self {
        let home = dirs::home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".into());
        let settings_path = default_settings_path();
        let settings = load_settings(&settings_path);
        let lens_path = settings.resolved_lenses_path();
        let (lens_file, engine) = LensFile::open(lens_path, &home, cc.egui_ctx.clone());
        let lens_cfg = engine.config().clone();

        let profiles = load_hosts_with_discovery(
            &settings.resolved_hosts_path(),
            settings.auto_discover_ssh_config,
        );
        let ctx = cc.egui_ctx.clone();
        let worker = spawn_worker(
            profiles.clone(),
            settings.resolved_snapshots_dir(),
            move || ctx.request_repaint(),
        );

        let mut hosts_order = Vec::new();
        let mut hosts = HashMap::new();
        for p in profiles {
            if settings.host_visible(&p.id) {
                hosts_order.push(p.id.clone());
            }
            hosts.insert(p.id.clone(), HostRuntimeState::new(p));
        }

        let local_profile = hosts[&HostId::LOCAL].profile.clone();
        let mut pane = PaneState::new(&local_profile);
        pane.layouts = settings.layouts.clone();
        let mut browse = HashMap::new();
        let initial_path = initial_path.map(|path| {
            let path = path.canonicalize().unwrap_or(path);
            path.to_string_lossy().into_owned()
        });
        if let Some(folder) = initial_path.clone() {
            pane.switch_resource(ResourceTab::Disk, &lens_cfg);
            browse.insert(HostId::LOCAL, BrowseState::new(folder));
        } else {
            pane.switch_resource(settings.default_tab, &lens_cfg);
        }

        configure_fonts(&cc.egui_ctx);
        let theme = theme_for(settings.theme);
        apply_theme(&cc.egui_ctx, &theme);

        let mut expanded_hosts = HashSet::new();
        expanded_hosts.insert(HostId::LOCAL);

        let inspector_choice = (!settings.show_inspector_on_startup).then_some(false);
        let mut app = Self {
            settings_path,
            settings_editor: SettingsEditor {
                section: SettingsSection::General,
                lens_path_draft: settings.lenses_config_path.clone(),
                storage: StoragePage::default(),
            },
            settings,
            lens_file,
            lens_cfg,
            engine: Arc::new(engine),
            browse,
            default_favorites: None,
            path_popup: None,
            mark_editor: None,
            hosts_order,
            hosts,
            expanded_hosts,
            pane,
            collector: Vec::new(),
            inspector_choice,
            worker,
            toasts: Vec::new(),
            undo: UndoHistory::load(heft_config::directory().join("undo.yaml")),
            add_ssh: AddSshModal {
                default_path: "~".into(),
                ..Default::default()
            },
            save_snap_modal: SaveSnapshotModal::default(),
            new_dim_modal: NewDimensionModal::default(),
            add_rule_modal: AddRuleModal::default(),
            add_excl_modal: AddExclusionModal::default(),
            confirm_delete: None,
            confirm_kill: None,
            palette: CommandPaletteState::default(),
            studio: LensStudioState::default(),
            snapshots: Vec::new(),
            auto_disk_snapshot: None,
            time_bars: HashMap::new(),
            activity_bars: HashMap::new(),
            save_after_scan: HashSet::new(),
            attach_menu_bar,
            menu_bar: None,
            menu_lenses: HashMap::new(),
            window_placed: false,
            quiet_agents: HashSet::new(),
        };

        app.watch_hosts();
        app.update_known_agents();
        app.open_storage_folder();
        if let Some(folder) = initial_path {
            app.start_scan(&HostId::LOCAL, &folder);
        }

        app
    }

    fn host_name(&self, id: &HostId) -> String {
        let host = self.hosts.get(id);
        host.map_or_else(
            || id.short_name().to_owned(),
            |host| host.profile.label.clone(),
        )
    }

    fn modal_open(&self) -> bool {
        self.palette.open
            || self.add_ssh.open
            || self.save_snap_modal.open
            || self.new_dim_modal.open
            || self.add_rule_modal.open
            || self.add_excl_modal.open
            || self.studio.removal.is_some()
            || self.confirm_delete.is_some()
            || self.confirm_kill.is_some()
    }

    fn theme(&self) -> Theme {
        theme_for(self.settings.theme)
    }

    fn navigate_host_resource(&mut self, hid: HostId, tab: ResourceTab) {
        let prev_hid = self.pane.host_id.clone();
        if prev_hid != hid {
            if !self.hosts.contains_key(&hid) {
                return;
            }
            self.pane.host_id = hid.clone();
            self.pane.shown_use = None;
            self.pane.selected_row = None;
            self.expanded_hosts.insert(hid.clone());
            self.ensure_remote_agent_if_needed(&hid);
            self.request_telemetry(&hid, Self::detail_for(tab));
        }

        self.enter_resource_tab(tab);
        self.maybe_open_saved_disk();
    }

    fn maybe_open_saved_disk(&mut self) {
        if self.pane.resource_tab == ResourceTab::Disk {
            self.load_saved_disk(self.pane.host_id.clone());
        }
    }

    fn load_saved_disk(&mut self, hid: HostId) {
        if self.auto_disk_snapshot.is_some() {
            return;
        }
        let Some(host) = self.hosts.get_mut(&hid) else {
            return;
        };
        if !host.wants_saved_disk() {
            return;
        }
        let Some(meta) = latest_disk_snapshot(&self.snapshots, &hid) else {
            return;
        };
        host.saved_disk_requested = true;
        let id = meta.id.clone();
        self.auto_disk_snapshot = Some(id.clone());
        if self
            .worker
            .tx
            .send(WorkerCommand::LoadSnapshot {
                id,
                slot: SnapshotSlot::LoadIntoDisk,
            })
            .is_err()
        {
            self.auto_disk_snapshot = None;
        }
    }

    fn find_app(&mut self, host_id: HostId, resource: Resource, name: String) {
        self.activity_bar_at(&host_id).choose(None);
        self.navigate_host_resource(host_id, resource.into());
        self.pane.search_filter = name;
        self.pane.set_page(resource, ResourcePage::Live);
    }

    fn show_device(&mut self, host_id: HostId, device: Panel) {
        self.navigate_host_resource(host_id, ResourceTab::HostDashboard);
        self.pane.shown_device = Some(device);
        self.pane.scroll_to_device = true;
    }

    fn enter_resource_tab(&mut self, tab: ResourceTab) {
        self.pane.shown_device = None;
        if tab == self.pane.resource_tab {
            return;
        }
        self.pane.switch_resource(tab, &self.lens_cfg);
    }

    fn open_save_snapshot_modal(&mut self) {
        self.save_snap_modal = SaveSnapshotModal {
            open: true,
            label: String::new(),
        };
    }

    fn open_storage_folder(&mut self) {
        self.settings_editor.storage = StoragePage::default();
        self.use_storage(self.settings.resolved_snapshots_dir());
        let _ = self.worker.tx.send(WorkerCommand::ListSnapshots);
    }

    fn use_storage(&self, folder: PathBuf) {
        let rules = self.settings.storage_rules.get(&folder);
        let rules = rules.copied().unwrap_or_default();
        let _ = self
            .worker
            .tx
            .send(WorkerCommand::UseStorage { folder, rules });
    }

    fn show_capacity(&mut self, resource: Resource, show: bool) {
        if show {
            self.settings.hidden_capacity.remove(&resource);
        } else {
            self.settings.hidden_capacity.insert(resource);
        }
        self.persist_settings();
    }

    fn persist_settings(&mut self) {
        if let Err(err) = save_settings(&self.settings_path, &self.settings) {
            self.push_toast(format!(tr!(failed_saving_settings_fmt), err = err), true);
        }
    }

    fn assign_path_to_mark(&mut self, dimension: String, mark: String, pattern: String) {
        let home = self.lens_cfg.home.clone();
        let named = |d: &&mut DimensionDef| d.dimension == dimension;
        let Some(dim) = self.lens_cfg.dimensions.iter_mut().find(named) else {
            return;
        };
        dim.clear_path(&expand_home(&pattern, &home), &home);
        let rules = dim.marks.entry(mark.clone()).or_default();
        rules.push(pattern.clone());
        let done = format!(
            tr!(categorized_fmt),
            dimension = dimension,
            mark = mark,
            pattern = pattern
        );
        self.keep_lens_rules(done);
    }

    fn clear_marks(&mut self, dimension: &str, patterns: &[String]) {
        let home = self.lens_cfg.home.clone();
        let named = |d: &&mut DimensionDef| d.dimension == dimension;
        let Some(dim) = self.lens_cfg.dimensions.iter_mut().find(named) else {
            return;
        };
        for pattern in patterns {
            dim.clear_path(&expand_home(pattern, &home), &home);
        }
        self.keep_lens_rules(format!(tr!(mark_removed_fmt), dimension = dimension));
    }

    fn keep_lens_rules(&mut self, done: String) {
        self.edit_rules();
        self.push_toast(done, false);
    }

    fn push_toast(&mut self, text: impl Into<String>, is_error: bool) {
        self.toasts.push(ToastMessage {
            text: text.into(),
            is_error,
            can_undo: false,
            created_at: Instant::now(),
        });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    fn can_scan(&mut self, host_id: &HostId) -> bool {
        if self.hosts.get(host_id).is_some_and(|host| host.removing) {
            self.push_toast(tr!(cleanup_running), true);
            return false;
        }
        self.ensure_remote_agent_if_needed(host_id);
        true
    }

    fn start_scan(&mut self, host_id: &HostId, path: &str) {
        if !self.can_scan(host_id) {
            self.save_after_scan.remove(host_id);
            return;
        }
        let Some(host) = self.hosts.get_mut(host_id) else {
            return;
        };
        host.last_error = None;
        if let Err(failure) = host
            .scan
            .start(&self.worker, path, self.settings.to_scan_options())
        {
            self.show_scan_failure(host_id, failure);
        }
    }

    fn show_scan_failure(&mut self, host_id: &HostId, failure: ScanFailure) {
        let message = match failure {
            ScanFailure::HostUnavailable => tr!(scan_host_unavailable).to_owned(),
            ScanFailure::WorkerUnavailable => tr!(scan_worker_unavailable).to_owned(),
            ScanFailure::Transport(message) => message,
        };
        if let Some(host) = self.hosts.get_mut(host_id) {
            host.last_error = Some(message.clone());
        }
        self.push_toast(
            format!(
                tr!(scan_error_fmt),
                host = self.host_name(host_id),
                message = message
            ),
            true,
        );
    }

    fn save_scan(&mut self, host_id: &HostId, label: String) {
        let Some(host) = self.hosts.get(host_id) else {
            return;
        };
        let Some(disk) = host.scan.live_disk().cloned() else {
            self.push_toast(tr!(scan_before_saving), true);
            return;
        };
        let _ = self.worker.tx.send(WorkerCommand::SaveSnapshot {
            host_id: host_id.clone(),
            host_name: host.profile.label.clone(),
            label,
            disk,
            max_nodes: self.settings.snapshot_max_nodes,
        });
    }

    fn recompile_lenses(&mut self) {
        match LensEngine::new(self.lens_cfg.clone()) {
            Ok(engine) => self.install_lenses(engine),
            Err(err) => {
                self.push_toast(format!(tr!(lens_rule_error_fmt), err = err), true);
            }
        }
    }

    fn install_lenses(&mut self, engine: LensEngine) {
        self.default_favorites = None;
        self.engine = Arc::new(engine);
        self.pane.forget_process_tree();
        for rows in &mut self.pane.process_rows {
            rows.forget_marks();
        }
        for host in self.hosts.values_mut() {
            if let Some(own) = host.lenses.take() {
                host.lenses = self.engine.at_home(&own.config().home).ok().map(Arc::new);
            }
            let lenses = host.lenses.as_ref().unwrap_or(&self.engine);
            host.scan.refresh_audit(&self.worker, lenses);
        }
    }

    fn refresh_scan_audit(&mut self, host_id: &HostId) {
        if let Some(host) = self.hosts.get_mut(host_id) {
            let lenses = host.lenses.as_ref().unwrap_or(&self.engine);
            host.scan.refresh_audit(&self.worker, lenses);
        }
    }

    fn drain_worker_events(&mut self, ctx: &egui::Context) {
        let mut removed = HashMap::<HostId, Vec<String>>::new();
        for _ in 0..self.worker.rx.len() {
            let Ok(evt) = self.worker.rx.try_recv() else {
                break;
            };
            match evt {
                WorkerEvent::CheckingAgent { host_id } => {
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.agent_status = AgentStatus::Installing(tr!(checking_remote_host).into());
                    }
                }
                WorkerEvent::AgentStatusUpdate { host_id, status } => {
                    self.receive_agent_status(&host_id, status);
                }
                WorkerEvent::Scan { host_id, update } => {
                    let change = self
                        .hosts
                        .get_mut(&host_id)
                        .and_then(|host| host.scan.apply(update));
                    match change {
                        Some(ScanChange::Preview) => ctx.request_repaint(),
                        None => {}
                        Some(ScanChange::Completed) => {
                            self.refresh_scan_audit(&host_id);
                            self.push_toast(
                                format!(tr!(scan_complete_on_fmt), host = self.host_name(&host_id)),
                                false,
                            );
                            self.finish_scan_for_time_bar(&host_id);
                        }
                        Some(ScanChange::Failed(failure)) => {
                            self.save_after_scan.remove(&host_id);
                            self.refresh_scan_audit(&host_id);
                            self.show_scan_failure(&host_id, failure)
                        }
                    }
                }
                WorkerEvent::Telemetry(reading) => {
                    let host_id = reading.host_id;
                    let snapshot = match reading.outcome {
                        Ok(snapshot) => Arc::unwrap_or_clone(snapshot),
                        Err(message) => {
                            if let Some(h) = self.hosts.get_mut(&host_id) {
                                h.last_error = Some(message);
                            }
                            continue;
                        }
                    };
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.telemetry_history.push(snapshot);
                        h.telemetry_used_agent = reading.used_agent;
                        h.last_error = None;
                    }
                    self.recheck_returned_host(&host_id);
                }
                WorkerEvent::FreeSpaceRead { host_id, history } => {
                    self.receive_free_space(&host_id, history);
                }
                WorkerEvent::ActivityRead { host_id, history } => {
                    self.activity_bar_at(&host_id).history = history;
                }
                WorkerEvent::StretchRead {
                    host_id,
                    during,
                    used,
                } => self.receive_stretch(&host_id, during, used),
                WorkerEvent::Browsed {
                    host_id,
                    ticket,
                    home,
                    reply,
                } => self.receive_browse(&host_id, ticket, home, *reply),
                WorkerEvent::DupeScanComplete { host_id, report } => {
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.dupe_scanning = false;
                        h.dupes = Some(report);
                    }
                    self.push_toast(
                        format!(
                            tr!(duplicate_scan_finished_on_fmt),
                            host = self.host_name(&host_id)
                        ),
                        false,
                    );
                }
                WorkerEvent::DupeScanError { host_id, message } => {
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.dupe_scanning = false;
                    }
                    self.push_toast(
                        format!(tr!(duplicate_scan_failed_fmt), message = message),
                        true,
                    );
                }
                WorkerEvent::Removed { host_id, path } => {
                    removed.entry(host_id).or_default().push(path);
                }
                WorkerEvent::ActionComplete {
                    host_id,
                    removal,
                    outcome,
                } => {
                    if removal {
                        if let Some(paths) = removed.remove(&host_id) {
                            self.apply_removals(ctx, &host_id, &paths);
                        }
                        if let Some(host) = self.hosts.get_mut(&host_id) {
                            host.removing = false;
                        }
                    }
                    self.finish_action(host_id, outcome)
                }
                WorkerEvent::SnapshotsListed(list) => {
                    self.snapshots = list;
                    self.settings_editor.storage.is_current = false;
                    self.maybe_open_saved_disk();
                }
                WorkerEvent::SnapshotSaved(meta) => {
                    self.push_toast(format!(tr!(saved_snapshot_fmt), meta.label), false);
                }
                WorkerEvent::SnapshotLoaded { slot, snapshot } => match slot {
                    SnapshotSlot::LoadIntoDisk => {
                        self.auto_disk_snapshot = None;
                        let host_id = snapshot.meta.host_id.clone();
                        let lenses = self.lenses_for(&host_id).clone();
                        if let Some(host) = self.hosts.get_mut(&host_id)
                            && host.scan.tree().is_none()
                            && !host.scan.running()
                            && host.scan.inspect_saved(&snapshot)
                        {
                            host.scan.refresh_audit(&self.worker, &lenses);
                        }
                    }
                    SnapshotSlot::TimeBar => {
                        if let Some(bar) = self.time_bars.get_mut(&snapshot.meta.host_id) {
                            bar.receive(&snapshot);
                        }
                    }
                },
                WorkerEvent::SnapshotUnreadable { id, message } => {
                    self.auto_disk_snapshot = None;
                    self.close_scan(&id);
                    self.push_toast(format!(tr!(snapshot_error_fmt), msg = message), true);
                }
                WorkerEvent::StorageMeasured(usage) => {
                    self.settings_editor.storage.measured(usage);
                }
                WorkerEvent::StorageRulesApplied => {
                    self.settings_editor.storage.is_current = false;
                }
                WorkerEvent::SnapshotsTidied(ids) => {
                    for id in &ids {
                        self.close_scan(id);
                    }
                    self.push_toast(format!(tr!(tidied_fmt), count = ids.len()), false);
                }
                WorkerEvent::SnapshotDeleted(id) => {
                    self.close_scan(&id);
                    let deleted = self.snapshots.iter().find(|saved| saved.id == id);
                    let name = deleted.map_or(id, |saved| saved.label.clone());
                    self.push_toast(format!(tr!(deleted_snapshot_fmt), name = name), false);
                }
                WorkerEvent::SnapshotError(msg) => {
                    self.auto_disk_snapshot = None;
                    self.push_toast(format!(tr!(snapshot_error_fmt), msg = msg), true);
                }
            }
        }
        for (host_id, paths) in removed {
            self.apply_removals(ctx, &host_id, &paths);
        }
    }

    fn apply_removals(&mut self, ctx: &egui::Context, host_id: &HostId, paths: &[String]) {
        if let Some(host) = self.hosts.get_mut(host_id) {
            host.scan.forget(paths);
        }
        if let Some(browse) = self.browse.get_mut(host_id) {
            browse.refresh_after_reply();
        }
        ctx.request_repaint();
    }

    fn detail_for(tab: ResourceTab) -> TelemetryDetail {
        match tab {
            ResourceTab::HostDashboard
            | ResourceTab::Cpu
            | ResourceTab::Memory
            | ResourceTab::Network => TelemetryDetail::Full,
            _ => TelemetryDetail::Summary,
        }
    }

    fn poll_detail(&self, id: &HostId) -> TelemetryDetail {
        if *id == self.pane.host_id {
            Self::detail_for(self.pane.resource_tab)
        } else {
            TelemetryDetail::Summary
        }
    }

    fn request_telemetry(&self, id: &HostId, detail: TelemetryDetail) {
        self.worker.telemetry.ask(id, Ask::now(detail));
    }

    fn retry_telemetry(&mut self, id: &HostId, detail: TelemetryDetail) {
        if let Some(host) = self.hosts.get_mut(id) {
            host.last_error = None;
        }
        self.request_telemetry(id, detail);
    }

    fn poll_interval(&self, id: &HostId, host: &HostRuntimeState) -> Option<Duration> {
        let focused = *id == self.pane.host_id && self.pane.resource_tab != ResourceTab::Overview;
        if !host.profile.is_remote() {
            return Some(Duration::from_millis(
                self.settings.local_poll_interval_ms.max(500),
            ));
        }
        if focused {
            return Some(Duration::from_millis(
                self.settings.remote_poll_interval_ms.max(1000),
            ));
        }
        let contacted = !host.telemetry_history.is_empty();
        let every = if host.last_error.is_none() { 30 } else { 300 };
        contacted.then_some(Duration::from_secs(every))
    }

    fn watch_hosts(&self) {
        for (id, host) in &self.hosts {
            if let Some(every) = self.poll_interval(id, host) {
                let detail = self.poll_detail(id);
                self.worker.telemetry.ask(id, Ask { every, detail });
            }
        }
    }

    fn apply_saved_view(&mut self, view_name: &str) {
        let Some(view) = self.lens_cfg.views.iter().find(|v| v.name == view_name) else {
            return;
        };
        self.pane
            .open(view.resource, ResourcePage::Live, &self.lens_cfg);
        self.pane.apply_saved_view(view);
    }

    fn inspector_shown(&self, ctx: &egui::Context) -> bool {
        let page = ctx.content_rect().width() - SIDEBAR_WIDTH - INSPECTOR_WIDTH;
        self.inspector_choice.unwrap_or(page >= NARROWEST_PAGE)
    }

    fn render_live_page(
        &mut self,
        ui: &mut egui::Ui,
        pane: &mut PaneState,
        host_id: &HostId,
        resource: Resource,
        theme: &Theme,
    ) {
        pane.view_bar(ui, resource, theme, |ui, pane| {
            self.render_route_bar_for_pane(ui, pane, theme);
        });
        egui::ScrollArea::vertical()
            .id_salt(("history", host_id, resource))
            .max_height(ui.available_height() * 0.47)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if resource == Resource::Disk {
                    self.render_time_bar(ui, host_id, theme);
                } else {
                    self.render_activity_bar(ui, pane, host_id, resource, theme);
                }
            });
        if resource == Resource::Disk {
            return self.render_browse_page(ui, pane, theme);
        }
        let columns = self.lens_columns(resource);
        let Some(host) = self.hosts.get(host_id) else {
            return;
        };
        let engine = host.lenses.as_ref().unwrap_or(&self.engine);
        let action = render_telemetry_view(
            ui,
            pane,
            host,
            engine,
            &columns,
            !self.settings.hidden_capacity.contains(&resource),
            theme,
        );
        self.handle_telemetry_action(host_id, action);
    }

    fn page_tools(
        &mut self,
        ui: &mut egui::Ui,
        pane: &PaneState,
        note: Option<String>,
        theme: &Theme,
    ) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let id = ui.scope_id();
            let shown = self.inspector_shown(ui.ctx());
            let icon = IconKind::Inspector;
            let hint = &with_shortcut(ui, tr!(toggle_inspector), Key::I);
            let inspector = id.with("page_inspector");
            if pane.has_inspector()
                && icon_button(ui, inspector, icon, 26.0, shown, hint, theme).clicked()
            {
                self.inspector_choice = Some(!shown);
            }
            if let Some(note) = note {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let text = RichText::new(&note).size(11.5).color(theme.text_dim);
                    ui.add(egui::Label::new(text).truncate());
                });
            }
        });
    }

    fn render_main_content(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let host_id = self.pane.host_id.clone();
        let border = Stroke::new(1.0_f32, with_alpha(theme.stroke, 0.45));

        egui::Frame::new()
            .fill(with_alpha(theme.surface, 0.55))
            .stroke(border)
            .corner_radius(cr(10.0))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                let mut pane = std::mem::replace(&mut self.pane, PaneState::placeholder());

                pane.default_disk_view = self.settings.default_disk_view;
                match pane.resource_tab {
                    ResourceTab::Overview | ResourceTab::HostDashboard => {
                        let input = OverviewInput {
                            fleet: &self.hosts_order,
                            hosts: &self.hosts,
                            active_host_id: &host_id,
                            snapshots: &self.snapshots,
                            lens_cfg: &self.lens_cfg,
                        };
                        let chosen = if pane.resource_tab == ResourceTab::HostDashboard {
                            let meters = self.attach_menu_bar.map(|_| &mut self.settings.menu_bar);
                            let battery_alert_pct = self.settings.battery_alert_threshold_pct;
                            render_dashboard(
                                ui,
                                &input,
                                meters,
                                battery_alert_pct,
                                &mut pane,
                                theme,
                            )
                        } else {
                            render_overview(ui, &input, theme)
                        };
                        match chosen {
                            OverviewAction::None => {}
                            OverviewAction::MetersChanged => self.persist_settings(),
                            OverviewAction::JumpTo {
                                host_id: target_hid,
                                tab,
                            } => {
                                self.pane = pane;
                                self.navigate_host_resource(target_hid, tab);
                                return;
                            }
                            OverviewAction::FindApp {
                                host_id: target_hid,
                                resource,
                                name,
                            } => {
                                self.pane = pane;
                                self.find_app(target_hid, resource, name);
                                return;
                            }
                            OverviewAction::StartScan {
                                host_id: target_hid,
                                path,
                            } => {
                                pane.set_page(Resource::Disk, ResourcePage::Live);
                                self.pane = pane;
                                self.navigate_host_resource(target_hid.clone(), ResourceTab::Disk);
                                self.start_scan(&target_hid, &path);
                                return;
                            }
                            OverviewAction::PollHost(target_hid) => {
                                self.ensure_remote_agent_if_needed(&target_hid);
                                self.retry_telemetry(
                                    &target_hid,
                                    Self::detail_for(pane.resource_tab),
                                );
                            }
                            OverviewAction::UpdateAgent(target_hid) => {
                                self.run_agent_task(&target_hid, AgentTask::Update);
                            }
                            OverviewAction::RefreshAllHosts => {
                                for hid in self.hosts_order.clone() {
                                    self.ensure_remote_agent_if_needed(&hid);
                                    self.request_telemetry(&hid, TelemetryDetail::Summary);
                                }
                                let _ = self.worker.tx.send(WorkerCommand::ListSnapshots);
                            }
                            OverviewAction::OpenAddSshModal => {
                                self.add_ssh.open = true;
                            }
                            OverviewAction::OpenSaveSnapshotModal => {
                                self.pane = pane;
                                self.open_save_snapshot_modal();
                                return;
                            }
                            OverviewAction::ApplyView(vname) => {
                                self.pane = pane;
                                self.apply_saved_view(&vname);
                                return;
                            }
                        }
                    }
                    ResourceTab::Disk => {
                        let host_label = self.host_name(&host_id);
                        let clean_count = self
                            .hosts
                            .get(&host_id)
                            .map_or(0, |h| h.scan.cleanables().len());

                        let page = pane.resource_tab.label();
                        host_page_header(ui, IconKind::Disk, &host_label, page, theme, |ui| {
                            ui.separator();
                            let cleanup_lbl = if clean_count > 0 {
                                format!(tr!(cleanup_fmt), clean_count = clean_count)
                            } else {
                                tr!(cleanup).to_string()
                            };
                            let live = (IconKind::Folder, tr!(browse));
                            page_tabs(ui, &mut pane, Resource::Disk, live, &cleanup_lbl, theme);
                            let sample = self
                                .hosts
                                .get(&host_id)
                                .and_then(|host| host.telemetry_history.latest());
                            let folder = self.browsed_folder(&host_id);
                            let line = sample.and_then(|sample| disk_line(sample, &folder));
                            self.page_tools(ui, &pane, line, theme);
                        });

                        match pane.page(Resource::Disk) {
                            ResourcePage::Live => {
                                let resource = Resource::Disk;
                                self.render_live_page(ui, &mut pane, &host_id, resource, theme);
                            }
                            ResourcePage::Cleanup => {
                                let folder = self.browsed_folder(&host_id);
                                if let Some(host) = self.hosts.get(&host_id) {
                                    let lenses = self.lenses_for(&host_id);
                                    let refuse = |path: &str| match host.scan.live_disk() {
                                        Some(_) => actions::protected_reason(lenses, path),
                                        None => Some(tr!(require_live_scan).to_owned()),
                                    };
                                    let view = CleanupView {
                                        host,
                                        folder: &folder,
                                        lenses: lenses.config(),
                                        is_local: host_id == HostId::LOCAL,
                                        duplicate_min_size: self
                                            .settings
                                            .default_dupe_min_size_kb
                                            .clamp(1, 1_048_576)
                                            * 1024,
                                        refuse: &refuse,
                                    };
                                    match render_cleanup_view(ui, &mut pane, &view, theme) {
                                        CleanupAction::None => {}
                                        CleanupAction::TrashSafe => self.trash_safe(&host_id),
                                        CleanupAction::Scan => self.start_scan(&host_id, &folder),
                                        CleanupAction::Browse(path) => {
                                            pane.set_page(Resource::Disk, ResourcePage::Live);
                                            self.show_time(
                                                &host_id,
                                                crate::time_bar::ShownTime::Now,
                                            );
                                            self.browse_at(&host_id).show(&mut pane.route, &path);
                                        }
                                        CleanupAction::Collect(items) => {
                                            for (p, b) in items {
                                                self.add_to_collector(&host_id, p, Shown::whole(b));
                                            }
                                        }
                                        CleanupAction::StartDupeScan { path, min_size } => {
                                            if let Some(h) = self.hosts.get_mut(&host_id) {
                                                h.dupe_scanning = true;
                                            }
                                            let _ =
                                                self.worker.tx.send(WorkerCommand::StartDupeScan {
                                                    host_id: host_id.clone(),
                                                    path,
                                                    min_size,
                                                });
                                        }
                                    }
                                }
                            }
                        }
                    }
                    ResourceTab::Cpu | ResourceTab::Memory | ResourceTab::Network => {
                        let resource = pane.resource_tab.resource().unwrap_or_default();
                        let host_label = self.host_name(&host_id);
                        let res_title = pane.resource_tab.label();
                        let res_icon = resource_icon(resource);

                        host_page_header(ui, res_icon, &host_label, res_title, theme, |ui| {
                            ui.separator();
                            let live = (res_icon, tr!(live));
                            page_tabs(ui, &mut pane, resource, live, tr!(cleanup), theme);
                            self.page_tools(ui, &pane, None, theme);
                        });

                        match pane.page(resource) {
                            ResourcePage::Live => {
                                if self.hosts.contains_key(&host_id) {
                                    self.render_live_page(ui, &mut pane, &host_id, resource, theme);
                                }
                            }
                            ResourcePage::Cleanup => {
                                if let Some(host) = self.hosts.get(&host_id) {
                                    let action = render_telemetry_cleanup_view(
                                        ui, &mut pane, host, resource, theme,
                                    );
                                    self.handle_telemetry_action(&host_id, action);
                                }
                            }
                        }
                    }
                    ResourceTab::Lenses => {
                        if let Some(host) = self.hosts.get(&host_id) {
                            match render_lenses_studio(
                                ui,
                                &mut self.studio,
                                &mut self.lens_cfg,
                                &self.engine,
                                host,
                                theme,
                            ) {
                                LensesStudioAction::None => {}
                                LensesStudioAction::ConfigUpdated => {
                                    self.edit_rules();
                                }
                                LensesStudioAction::SaveConfig => match self.save_rules(false) {
                                    Ok(()) => {
                                        self.push_toast(
                                            format!(
                                                tr!(saved_lens_rules_to_fmt),
                                                self.lens_file.path.display()
                                            ),
                                            false,
                                        );
                                    }
                                    Err(err) => {
                                        self.push_toast(
                                            format!(tr!(failed_saving_yaml_fmt), err = err),
                                            true,
                                        );
                                    }
                                },
                                LensesStudioAction::RecomputeAudit => {
                                    self.refresh_scan_audit(&host_id);
                                }
                                LensesStudioAction::OpenNewDimensionModal => {
                                    self.open_new_lens();
                                }
                                LensesStudioAction::OpenAddRuleModal {
                                    dimension_idx,
                                    prefill_pattern,
                                } => {
                                    self.add_rule_modal = AddRuleModal {
                                        open: true,
                                        dimension_idx,
                                        mark: String::new(),
                                        pattern: prefill_pattern,
                                        is_each: false,
                                    };
                                }
                                LensesStudioAction::AssignPathToMark {
                                    dimension,
                                    mark,
                                    pattern,
                                } => {
                                    self.assign_path_to_mark(dimension, mark, pattern);
                                }
                            }
                        }
                    }
                    ResourceTab::Settings => {
                        if self.settings_editor.wants_storage() {
                            let _ = self.worker.tx.send(WorkerCommand::MeasureStorage);
                        }
                        match render_settings_view(
                            ui,
                            &mut self.settings_editor,
                            &mut self.settings,
                            &self.hosts_order,
                            &self.hosts,
                            self.attach_menu_bar.is_some(),
                            theme,
                        ) {
                            SettingsAction::None => {}
                            SettingsAction::SettingsChanged => {
                                self.persist_settings();
                            }
                            SettingsAction::StorageRulesChanged(folder) => {
                                self.persist_settings();
                                self.use_storage(folder);
                            }
                            SettingsAction::OpenFolder(folder) => {
                                self.report_launch(heft_scanner::open_path(&folder));
                            }
                            SettingsAction::ThemeSelected(tk) => {
                                self.settings.theme = tk;
                                let t = theme_for(tk);
                                apply_theme(ui.ctx(), &t);
                                self.persist_settings();
                            }
                            SettingsAction::ReloadStoragePaths => {
                                self.pane = pane;
                                if let Err(err) = self.apply_lens_path(ui.ctx()) {
                                    self.push_toast(err.to_string(), true);
                                    return;
                                }
                                self.persist_settings();
                                self.open_storage_folder();
                                self.push_toast(tr!(reloaded_storage_paths_snapshots), false);
                                return;
                            }
                            SettingsAction::OpenAddSshModal => {
                                self.add_ssh.open = true;
                            }
                            SettingsAction::OpenAddExclusionModal => {
                                self.add_excl_modal = AddExclusionModal {
                                    open: true,
                                    pattern: String::new(),
                                };
                            }
                            SettingsAction::SetHostVisible(id, visible) => {
                                let mut next = self.settings.clone();
                                next.set_host_visible(&id, visible);
                                if let Err(error) = save_settings(&self.settings_path, &next) {
                                    self.push_toast(error.to_string(), true);
                                } else {
                                    self.settings = next;
                                    self.hosts_order.retain(|hid| hid != &id);
                                    if visible && self.hosts.contains_key(&id) {
                                        self.hosts_order.push(id);
                                    }
                                }
                            }
                            SettingsAction::RemoveCustomHost(rm_id) => {
                                let profiles: Vec<_> = self
                                    .hosts
                                    .values()
                                    .filter(|h| h.profile.id != rm_id)
                                    .map(|h| h.profile.clone())
                                    .collect();
                                if let Err(error) = save_custom_hosts(
                                    &self.settings.resolved_hosts_path(),
                                    &profiles,
                                ) {
                                    self.push_toast(error.to_string(), true);
                                } else {
                                    let host = self.host_name(&rm_id);
                                    self.hosts.remove(&rm_id);
                                    self.hosts_order.retain(|id| id != &rm_id);
                                    self.browse.remove(&rm_id);
                                    if self.settings.host_group(&rm_id).is_some() {
                                        self.settings.set_host_group(&rm_id, "");
                                        self.persist_settings();
                                    }
                                    let _ = self
                                        .worker
                                        .tx
                                        .send(WorkerCommand::UnregisterHost(rm_id.clone()));
                                    self.push_toast(
                                        format!(tr!(removed_host_fmt), host = host),
                                        false,
                                    );
                                }
                            }
                            SettingsAction::RunAgentTask(hid, task) => {
                                self.run_agent_task(&hid, task);
                            }
                            SettingsAction::UpdateAllAgents => self.update_all_agents(),
                            SettingsAction::RediscoverHosts => {
                                self.persist_settings();
                                let loaded = load_hosts_with_discovery(
                                    &self.settings.resolved_hosts_path(),
                                    self.settings.auto_discover_ssh_config,
                                );
                                let mut new_order = Vec::new();
                                let mut new_map = HashMap::new();
                                for p in loaded {
                                    let _ =
                                        self.worker.tx.send(WorkerCommand::RegisterHost(p.clone()));
                                    if self.settings.host_visible(&p.id) {
                                        new_order.push(p.id.clone());
                                    }
                                    if let Some(existing) = self.hosts.remove(&p.id) {
                                        new_map.insert(p.id.clone(), existing);
                                    } else {
                                        new_map.insert(p.id.clone(), HostRuntimeState::new(p));
                                    }
                                }
                                self.hosts_order = new_order;
                                self.hosts = new_map;
                                self.push_toast(tr!(reloaded_host_list), false);
                            }
                            SettingsAction::ResetDefaults => {
                                pane.layouts.clear();
                                self.settings = AppSettings {
                                    hidden_hosts: self.settings.hidden_hosts.clone(),
                                    ..AppSettings::default()
                                };
                                self.settings_editor
                                    .lens_path_draft
                                    .clone_from(&self.settings.lenses_config_path);
                                let t = theme_for(self.settings.theme);
                                apply_theme(ui.ctx(), &t);
                                self.persist_settings();
                                self.open_storage_folder();
                                self.push_toast(tr!(settings_reset_to_defaults), false);
                            }
                        }
                        self.expanded_hosts
                            .retain(|id| self.hosts_order.contains(id));
                        if !self.hosts_order.contains(&pane.host_id) {
                            pane = PaneState::new(&self.hosts[&HostId::LOCAL].profile);
                            pane.layouts.clone_from(&self.settings.layouts);
                            pane.resource_tab = ResourceTab::Settings;
                        }
                    }
                }

                if pane.layouts != self.settings.layouts && !ui.input(|i| i.pointer.any_down()) {
                    self.settings.layouts.clone_from(&pane.layouts);
                    self.persist_settings();
                }
                self.pane = pane;
            });
    }

    fn render_route_bar_for_pane(
        &mut self,
        ui: &mut egui::Ui,
        pane: &mut PaneState,
        theme: &Theme,
    ) {
        let Some(resource) = pane.resource_tab.resource() else {
            return;
        };
        let is_disk = resource == Resource::Disk;
        let host = self.hosts.get(&pane.host_id).filter(|_| is_disk);
        let scans = host
            .map(|host| &host.scan)
            .zip(self.time_bars.get(&pane.host_id));
        let audit = scans
            .filter(|(_, bar)| bar.shown().shown_scan().is_none())
            .and_then(|(scan, _)| scan.audit());
        let sizes = scans.and_then(|(scan, bar)| bar.trees(scan)?.sizes);
        let browse = self.browse.get_mut(&pane.host_id).filter(|_| is_disk);
        let gather = browse.and_then(|browse| browse.gather_choice(&pane.route, sizes));
        let bar = LensBar {
            lenses: &self.lens_cfg,
            resource,
            resource_name: pane.resource_tab.label(),
            saved_view: pane.active_saved_view.as_deref(),
            view_name: &mut self.studio.save_view_name,
            is_grouped: is_disk
                || pane
                    .layouts
                    .get(&resource)
                    .is_some_and(|views| views.shows_groups()),
            audit: audit.map(|audit| &**audit),
        };
        let extras = |ui: &mut egui::Ui| {
            if let Some((gather, covered)) = gather {
                gather_choice(ui, gather, covered, theme);
            }
        };
        if let Some(action) = bar.show(ui, &mut pane.route, theme, extras) {
            self.run_lens_bar(pane, action);
        }
    }

    fn apply_view(&mut self, pane: &mut PaneState, name: &str) {
        let resource = pane.resource_tab.resource();
        let Some(view) = resource.and_then(|here| self.lens_cfg.view_of(here, name)) else {
            return;
        };
        pane.apply_saved_view(view);
    }

    fn save_view(&mut self, pane: &mut PaneState, name: String, route: LensRoute) {
        let Some(resource) = pane.resource_tab.resource() else {
            return;
        };
        let before = self.lens_cfg.views.clone();
        let describe =
            |route: &LensRoute| format!(tr!(custom_route_fmt), route.arrange.join(" → "));
        let same = |v: &&mut LensViewDef| v.resource == resource && v.name == name;
        if let Some(view) = self.lens_cfg.views.iter_mut().find(same) {
            if view.description == describe(&view.route) {
                view.description = describe(&route);
            }
            view.route = route;
        } else {
            self.lens_cfg.views.push(LensViewDef {
                name: name.clone(),
                description: describe(&route),
                resource,
                route,
            });
        }
        let done = format!(tr!(saved_view_fmt), name = name);
        if self.keep_views(before, done) {
            pane.active_saved_view = Some(name);
        }
    }

    fn rename_view(&mut self, pane: &mut PaneState, from: &str, to: String) {
        let resource = pane.resource_tab.resource();
        let before = self.lens_cfg.views.clone();
        let same = |v: &&mut LensViewDef| Some(v.resource) == resource && v.name == from;
        let Some(view) = self.lens_cfg.views.iter_mut().find(same) else {
            return;
        };
        view.name.clone_from(&to);
        let done = format!(tr!(renamed_view_fmt), from = from, to = to);
        if self.keep_views(before, done) {
            pane.active_saved_view = Some(to);
        }
    }

    fn delete_view(&mut self, pane: &mut PaneState, name: &str) {
        let resource = pane.resource_tab.resource();
        let before = self.lens_cfg.views.clone();
        let other = |v: &LensViewDef| Some(v.resource) != resource || v.name != name;
        self.lens_cfg.views.retain(other);
        if self.keep_views(before, format!(tr!(deleted_view_fmt), name = name)) {
            pane.active_saved_view = None;
        }
    }

    fn keep_views(&mut self, before: Vec<LensViewDef>, done: String) -> bool {
        self.studio.save_view_name.clear();
        let saved = self.save_rules(false);
        match &saved {
            Ok(()) => self.push_toast(done, false),
            Err(error) => {
                self.lens_cfg.views = before;
                self.push_toast(format!(tr!(failed_saving_yaml_fmt), err = error), true);
            }
        }
        saved.is_ok()
    }

    fn run_page_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::I)) && self.pane.has_inspector()
        {
            self.inspector_choice = Some(!self.inspector_shown(ctx));
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.open_save_snapshot_modal();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.pane.resource_tab = ResourceTab::Settings;
        }
    }

    fn render_modals(&mut self, ctx: &egui::Context, theme: &Theme) {
        self.render_add_host_dialog(ctx, theme);
        self.render_save_snapshot_dialog(ctx, theme);
        self.render_new_dimension_dialog(ctx, theme);
        self.render_add_rule_dialog(ctx, theme);
        self.render_rules_removal_dialog(ctx, theme);
        if self.studio.question_edited && !ctx.text_edit_focused() {
            self.studio.question_edited = false;
            self.edit_rules();
        }
        self.render_exclusion_dialog(ctx, theme);
        self.render_action_dialogs(ctx, theme);

        if self.palette.open {
            let place = (Align2::CENTER_TOP, Vec2::new(0.0, 72.0));
            let palette = Id::unique("command_palette");
            let ((), is_dismissed) = show_modal(ctx, palette, place, 480.0, |ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.palette.query)
                        .hint_text(tr!(jump_to_host_resource_tab_multi_lens_view))
                        .desired_width(f32::INFINITY),
                );
                resp.request_focus();

                let q = self.palette.query.trim().to_lowercase();
                enum CmdItem {
                    SwitchHost(HostId),
                    SwitchTab(ResourceTab),
                    OpenCleanup,
                    ApplyView(String),
                    SetTheme(ThemeKind),
                    JumpPath(String),
                    SaveSnapshot,
                }
                let mut items: Vec<(String, CmdItem)> = Vec::new();

                items.push((
                    with_shortcut(ui, tr!(snapshot_save_current_scan), Key::S),
                    CmdItem::SaveSnapshot,
                ));

                for id in &self.hosts_order {
                    if let Some(h) = self.hosts.get(id) {
                        items.push((
                            format!(tr!(host_fmt), h.profile.label),
                            CmdItem::SwitchHost(id.clone()),
                        ));
                    }
                }
                for rt in ResourceTab::ALL {
                    items.push((format!(tr!(view_fmt), rt.label()), CmdItem::SwitchTab(rt)));
                }
                items.push((
                    tr!(view_cleanup_active_resource).to_string(),
                    CmdItem::OpenCleanup,
                ));
                for v in &self.lens_cfg.views {
                    items.push((
                        format!(tr!(multi_lens_fmt), v.name, v.route.arrange.join(" → ")),
                        CmdItem::ApplyView(v.name.clone()),
                    ));
                }
                for tk in ThemeKind::ALL {
                    items.push((format!(tr!(theme_fmt), tk.label()), CmdItem::SetTheme(tk)));
                }
                items.retain(|(label, _)| q.is_empty() || label.to_lowercase().contains(&q));

                let host = self.hosts.get(&self.pane.host_id);
                let tree = host.and_then(|host| host.scan.tree());
                let (paths, path_count) =
                    tree.map_or((&[][..], 0), |tree| self.palette.found.of(tree, &q));
                let matches = items.len() + path_count;
                let free_rows = PALETTE_ROWS.saturating_sub(items.len());
                let path_rows = paths.len().min(free_rows.max(PALETTE_ROWS / 2));
                items.truncate(PALETTE_ROWS - path_rows);
                for (_, path, bytes) in &paths[..path_rows] {
                    items.push((
                        format!(tr!(path_fmt), path, format_bytes(*bytes)),
                        CmdItem::JumpPath(path.clone()),
                    ));
                }
                let hidden = matches - items.len();

                if !items.is_empty() {
                    if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                        self.palette.selected_idx = (self.palette.selected_idx + 1) % items.len();
                    } else if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                        self.palette.selected_idx = self
                            .palette
                            .selected_idx
                            .checked_sub(1)
                            .unwrap_or(items.len() - 1);
                    }
                    self.palette.selected_idx = self.palette.selected_idx.min(items.len() - 1);
                } else {
                    self.palette.selected_idx = 0;
                }

                let mut triggered: Option<CmdItem> = None;
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .show(ui, |ui| {
                        for (idx, (label, cmd)) in items.into_iter().enumerate() {
                            let selected = idx == self.palette.selected_idx;
                            if ui.selectable_label(selected, label).clicked()
                                || (selected && ui.input(|i| i.key_pressed(Key::Enter)))
                            {
                                triggered = Some(cmd);
                                break;
                            }
                        }
                    });
                let note = if matches == 0 && tree.is_none() {
                    Some(tr!(no_command_matches).to_string())
                } else if matches == 0 {
                    Some(tr!(nothing_matches).to_string())
                } else if hidden > 0 {
                    Some(format!(tr!(palette_more_fmt), count = hidden))
                } else {
                    None
                };
                if let Some(note) = note {
                    ui.label(RichText::new(note).size(12.0).color(theme.text_dim));
                }

                if let Some(cmd) = triggered {
                    match cmd {
                        CmdItem::SwitchHost(hid) => {
                            let shown = self.pane.resource_tab.resource();
                            let target_tab = shown.unwrap_or_default().into();
                            self.navigate_host_resource(hid, target_tab);
                        }
                        CmdItem::SwitchTab(rt) => {
                            self.enter_resource_tab(rt);
                            self.maybe_open_saved_disk();
                        }
                        CmdItem::OpenCleanup => {
                            let shown = self.pane.resource_tab.resource();
                            let resource = shown.unwrap_or_default();
                            self.pane
                                .open(resource, ResourcePage::Cleanup, &self.lens_cfg);
                        }
                        CmdItem::ApplyView(vname) => {
                            self.apply_saved_view(&vname);
                        }
                        CmdItem::SetTheme(tk) => {
                            self.settings.theme = tk;
                            let t = theme_for(tk);
                            apply_theme(ctx, &t);
                            self.persist_settings();
                        }
                        CmdItem::JumpPath(path) => {
                            let host_id = self.pane.host_id.clone();
                            self.show_in_browse(&host_id, &path);
                        }
                        CmdItem::SaveSnapshot => {
                            self.open_save_snapshot_modal();
                        }
                    }
                    self.palette.open = false;
                    self.palette.query.clear();
                }
            });
            if is_dismissed {
                self.palette.open = false;
            }
        }
    }
}

impl eframe::App for HeftApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_worker_events(ctx);
        self.run_menu_bar(ctx);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        #[cfg(feature = "diagnostics")]
        let _measurement = heft_application::diagnostics::Operation::DesktopUi.start();
        let ctx = &root.ctx().clone();
        self.place_menu_bar(ctx);
        self.watch_hosts();

        let any_busy = self.hosts.values().any(|h| {
            h.scan.running()
                || matches!(h.agent_status, AgentStatus::Installing(_))
                || h.dupe_scanning
        });
        if any_busy {
            ctx.request_repaint_after(Duration::from_millis(120));
        }

        if (self.palette.open || !self.modal_open())
            && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K))
        {
            self.palette.open = !self.palette.open;
        }
        if !self.modal_open() {
            self.run_page_shortcuts(ctx);
        }

        self.pane.takes_keys = !self.modal_open() && page_takes_keys(ctx);
        if self.pane.takes_keys {
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
                self.undo_last();
            }
            let mut switched_tab: Option<ResourceTab> = None;
            ctx.input(|i| {
                if i.key_pressed(Key::Num1) {
                    switched_tab = Some(ResourceTab::Overview);
                } else if i.key_pressed(Key::Num2) {
                    switched_tab = Some(ResourceTab::Disk);
                } else if i.key_pressed(Key::Num3) {
                    switched_tab = Some(ResourceTab::Cpu);
                } else if i.key_pressed(Key::Num4) {
                    switched_tab = Some(ResourceTab::Memory);
                } else if i.key_pressed(Key::Num5) {
                    switched_tab = Some(ResourceTab::Network);
                } else if i.key_pressed(Key::Num6) {
                    switched_tab = Some(ResourceTab::Lenses);
                } else if i.key_pressed(Key::Num7) {
                    switched_tab = Some(ResourceTab::Settings);
                } else if i.key_pressed(Key::M) && self.pane.resource_tab.resource().is_some() {
                    self.pane.route.arrange = if self.pane.route.arrange.is_empty() {
                        self.pane.resource_tab.default_groups(&self.lens_cfg)
                    } else {
                        Vec::new()
                    };
                    self.pane.regroup();
                } else if i.key_pressed(Key::Slash) {
                    self.pane.focus_search_requested = true;
                }
            });
            if let Some(tab) = switched_tab {
                self.enter_resource_tab(tab);
                self.maybe_open_saved_disk();
            }
        }

        let remaining = |toast: &ToastMessage| {
            let lifetime = if toast.can_undo {
                UNDO_TOAST_LIFETIME
            } else {
                TOAST_LIFETIME
            };
            lifetime.saturating_sub(toast.created_at.elapsed())
        };
        self.toasts.retain(|toast| !remaining(toast).is_zero());
        if let Some(next) = self.toasts.iter().map(remaining).min() {
            ctx.request_repaint_after(next);
        }

        let theme = self.theme();

        let screen_rect = ctx.input(|i| i.viewport_rect());
        let bg_painter = ctx.layer_painter(egui::LayerId::background());
        vgradient(&bg_painter, screen_rect, theme.bg_top, theme.bg_bottom);

        self.refresh_rules(root);
        self.poll_browse(ctx);
        egui::Panel::left("heft_left_rail")
            .resizable(false)
            .exact_size(SIDEBAR_WIDTH)
            .frame(
                egui::Frame::new()
                    .fill(with_alpha(theme.surface, 0.78))
                    .stroke(Stroke::new(1.0_f32, with_alpha(theme.stroke, 0.7)))
                    .inner_margin(egui::Margin::same(10)),
            )
            .show(root, |ui| {
                if self.browse_visible()
                    && egui::DragAndDrop::has_payload_of_type::<LensDragPayload>(ctx)
                {
                    let lenses = self.lenses_for(&self.pane.host_id).config();
                    if let Some(drop) = render_mark_dock(ui, lenses, &theme) {
                        self.assign_path_to_mark(drop.dimension, drop.mark, drop.pattern);
                    }
                    return;
                }
                egui::Panel::bottom("heft_rail_footer")
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        ui.add_space(6.0);
                        egui::Frame::new()
                            .fill(with_alpha(theme.bg_bottom, 0.90))
                            .stroke(Stroke::new(1.0_f32, theme.stroke))
                            .corner_radius(cr(8.0))
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    if icon_button(
                                        ui,
                                        ui.scope_id().with("rail_util_settings"),
                                        IconKind::Settings,
                                        26.0,
                                        self.pane.resource_tab == ResourceTab::Settings,
                                        &with_shortcut(ui, tr!(settings), Key::Comma),
                                        &theme,
                                    )
                                    .clicked()
                                    {
                                        self.pane.resource_tab = ResourceTab::Settings;
                                    }

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if icon_button(
                                                ui,
                                                ui.scope_id().with("rail_util_search"),
                                                IconKind::Search,
                                                26.0,
                                                self.palette.open,
                                                &with_shortcut(ui, tr!(command_palette), Key::K),
                                                &theme,
                                            )
                                            .clicked()
                                            {
                                                self.palette.open = true;
                                            }
                                        },
                                    );
                                });
                            });
                    });

                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(tr!(heft))
                                .size(15.5)
                                .strong()
                                .color(theme.accent),
                        );
                        ui.add_space(8.0);

                        if sidebar_nav_row(
                            ui,
                            heft_ui::NavItem {
                                kind: IconKind::Activity,
                                label: tr!(overview),
                                trailing: None,
                                active: self.pane.resource_tab == ResourceTab::Overview,
                                indent: 0.0,
                            },
                            &theme,
                        )
                        .clicked()
                        {
                            self.pane.resource_tab = ResourceTab::Overview;
                        }
                        ui.add_space(2.0);
                        if sidebar_nav_row(
                            ui,
                            heft_ui::NavItem {
                                kind: IconKind::Lenses,
                                label: tr!(lenses),
                                trailing: None,
                                active: self.pane.resource_tab == ResourceTab::Lenses,
                                indent: 0.0,
                            },
                            &theme,
                        )
                        .clicked()
                        {
                            self.pane.resource_tab = ResourceTab::Lenses;
                        }

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);

                        ui.horizontal(|ui| {
                            if ui
                                .button(
                                    RichText::new(tr!(hosts))
                                        .size(10.5)
                                        .strong()
                                        .color(theme.text_dim),
                                )
                                .on_hover_text(tr!(hosts_ssh))
                                .clicked()
                            {
                                self.settings_editor.section = SettingsSection::Hosts;
                                self.enter_resource_tab(ResourceTab::Settings);
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if icon_button(
                                        ui,
                                        ui.scope_id().with("rail_add_ssh_btn"),
                                        IconKind::Plus,
                                        20.0,
                                        false,
                                        tr!(add_ssh_host),
                                        &theme,
                                    )
                                    .clicked()
                                    {
                                        self.add_ssh.open = true;
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);

                        let mut hosts_order = self.hosts_order.clone();
                        hosts_order.sort_by_key(|id| self.settings.host_group(id));
                        let active_host_id = self.pane.host_id.clone();
                        let cur_rt = self.pane.resource_tab;
                        let mut nav_req: Option<(HostId, ResourceTab)> = None;
                        let mut battery_req: Option<HostId> = None;
                        let mut new_meters = None;
                        let mut toggle_host: Option<HostId> = None;

                        egui::ScrollArea::vertical()
                            .id_salt("sidebar_hosts_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let mut previous_group = None;
                                for hid in &hosts_order {
                                    let Some(host) = self.hosts.get(hid) else {
                                        continue;
                                    };
                                    let group = self.settings.host_group(hid);
                                    if group != previous_group
                                        && let Some(label) = group
                                    {
                                        ui.separator();
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(label)
                                                    .strong()
                                                    .size(12.0)
                                                    .color(theme.text_dim),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(label);
                                    }
                                    previous_group = group;
                                    let is_expanded = self.expanded_hosts.contains(hid);
                                    let is_active_host = *hid == active_host_id;

                                    let name = &host.profile.label;
                                    let hdr_resp = selectable_row(ui, 26.0, false, &theme);
                                    hdr_resp
                                        .widget_info(|| button_info(true, is_active_host, name));
                                    let hdr_rect = hdr_resp.rect;
                                    let chev_rect = egui::Rect::from_min_size(
                                        egui::Pos2::new(
                                            hdr_rect.left() + 4.0,
                                            hdr_rect.center().y - 5.5,
                                        ),
                                        Vec2::splat(11.0),
                                    );
                                    paint_icon(
                                        ui.painter(),
                                        chev_rect,
                                        if is_expanded {
                                            IconKind::ChevronDown
                                        } else {
                                            IconKind::ChevronRight
                                        },
                                        theme.text_dim,
                                        1.4,
                                    );
                                    let host_icon_rect = egui::Rect::from_min_size(
                                        egui::Pos2::new(
                                            chev_rect.right() + 4.0,
                                            hdr_rect.center().y - 6.5,
                                        ),
                                        Vec2::splat(13.0),
                                    );
                                    paint_icon(
                                        ui.painter(),
                                        host_icon_rect,
                                        if host.profile.is_remote() {
                                            IconKind::HostRemote
                                        } else {
                                            IconKind::HostLocal
                                        },
                                        if is_active_host {
                                            theme.accent
                                        } else {
                                            theme.text_dim
                                        },
                                        1.45,
                                    );
                                    let name_left = host_icon_rect.right() + 6.0;
                                    let name_right = hdr_rect.right() - 16.0;
                                    let font = egui::FontId::proportional(12.5);
                                    let room = name_right - name_left;
                                    let short = truncate_text(ui.painter(), name, &font, room);
                                    if short != *name {
                                        hdr_resp.clone().on_hover_text(name);
                                    }
                                    ui.painter().text(
                                        egui::Pos2::new(name_left, hdr_rect.center().y),
                                        Align2::LEFT_CENTER,
                                        short,
                                        font,
                                        if is_active_host {
                                            theme.text
                                        } else {
                                            theme.text_dim
                                        },
                                    );
                                    if host.profile.is_remote() {
                                        let status_col = match &host.agent_status {
                                            AgentStatus::Ready(_) => Some(theme.ok),
                                            AgentStatus::Installing(_) => Some(theme.accent),
                                            AgentStatus::Outdated(_)
                                            | AgentStatus::Missing(Some(_))
                                            | AgentStatus::Unreachable(_) => Some(theme.warn),
                                            AgentStatus::Unknown | AgentStatus::Missing(None) => {
                                                None
                                            }
                                        };
                                        if let Some(sc) = status_col {
                                            ui.painter().circle_filled(
                                                egui::Pos2::new(
                                                    hdr_rect.right() - 8.0,
                                                    hdr_rect.center().y,
                                                ),
                                                3.2,
                                                sc,
                                            );
                                        }
                                    }

                                    if hdr_resp.clicked() {
                                        if hdr_resp
                                            .interact_pointer_pos()
                                            .is_some_and(|pos| pos.x < host_icon_rect.left())
                                        {
                                            toggle_host = Some(hid.clone());
                                        } else {
                                            nav_req =
                                                Some((hid.clone(), ResourceTab::HostDashboard));
                                        }
                                    }

                                    if is_expanded {
                                        let snap = host.telemetry_history.latest();
                                        let (disk_str, disk_col) = if let Some(vol) =
                                            snap.and_then(|s| {
                                                let folder = self.browsed_folder(hid);
                                                let path = if folder.starts_with('~') {
                                                    "/"
                                                } else {
                                                    folder.as_str()
                                                };
                                                s.volume_for_path(path)
                                            }) {
                                            let pct = vol.used_pct();
                                            let col =
                                                disk_alert(pct, &theme).unwrap_or(theme.text_dim);
                                            (format!("{pct:.0}%"), col)
                                        } else if let Some(tree) = host.scan.tree() {
                                            (format_bytes(tree.total_bytes()), theme.text_dim)
                                        } else {
                                            ("—".into(), theme.text_faint)
                                        };

                                        let (cpu_str, cpu_col) = if let Some(s) = snap {
                                            let pct = s.cpu.total_pct;
                                            let col =
                                                if pct >= self.settings.cpu_alert_threshold_pct {
                                                    theme.danger
                                                } else if pct >= 70.0 {
                                                    theme.warn
                                                } else {
                                                    theme.text_dim
                                                };
                                            (format!("{pct:.0}%"), col)
                                        } else {
                                            ("—".into(), theme.text_faint)
                                        };

                                        let (mem_str, mem_col) = if let Some(s) = snap {
                                            let pct = s.memory.used_pct();
                                            let col =
                                                if pct >= self.settings.mem_alert_threshold_pct {
                                                    theme.danger
                                                } else if pct >= 75.0 {
                                                    theme.warn
                                                } else {
                                                    theme.text_dim
                                                };
                                            (format!("{pct:.0}%"), col)
                                        } else {
                                            ("—".into(), theme.text_faint)
                                        };

                                        let network = snap.and_then(|s| s.network);
                                        let network = match network.map(|n| n.per_sec()) {
                                            Some(rate) => (
                                                Resource::Network.unit().format(rate),
                                                theme.text_dim,
                                            ),
                                            None => ("—".into(), theme.text_faint),
                                        };

                                        for (resource, (metric_lbl, metric_col)) in [
                                            (Resource::Disk, (disk_str, disk_col)),
                                            (Resource::Cpu, (cpu_str, cpu_col)),
                                            (Resource::Memory, (mem_str, mem_col)),
                                            (Resource::Network, network),
                                        ] {
                                            let rt = ResourceTab::from(resource);
                                            let row = sidebar_nav_row(
                                                ui,
                                                heft_ui::NavItem {
                                                    kind: resource_icon(resource),
                                                    label: rt.label(),
                                                    trailing: Some((&metric_lbl, metric_col)),
                                                    active: is_active_host && cur_rt == rt,
                                                    indent: 14.0,
                                                },
                                                &theme,
                                            );
                                            if row.clicked() {
                                                nav_req = Some((hid.clone(), rt));
                                            }
                                            let meters = self
                                                .attach_menu_bar
                                                .map(|_| &self.settings.menu_bar);
                                            let edited = menu_bar::meter_menu(
                                                &row, meters, hid, resource, &theme,
                                            );
                                            if edited.is_some() {
                                                new_meters = edited;
                                            }
                                        }
                                        if let Some(hardware) = snap.map(|s| &s.hardware)
                                            && let Some(level) = hardware.battery_pct
                                        {
                                            let color = if low_battery(
                                                hardware,
                                                self.settings.battery_alert_threshold_pct,
                                            ) {
                                                theme.warn
                                            } else {
                                                theme.text_dim
                                            };
                                            let value = format!(tr!(activity_whole_pct_fmt), level);
                                            let row = sidebar_nav_row(
                                                ui,
                                                heft_ui::NavItem {
                                                    kind: Panel::Battery.icon(),
                                                    label: Panel::Battery.label(),
                                                    trailing: Some((&value, color)),
                                                    active: is_active_host
                                                        && cur_rt == ResourceTab::HostDashboard
                                                        && self.pane.shown_device
                                                            == Some(Panel::Battery),
                                                    indent: 14.0,
                                                },
                                                &theme,
                                            );
                                            if row.clicked() {
                                                battery_req = Some(hid.clone());
                                            }
                                        }
                                        ui.add_space(4.0);
                                    }
                                }
                            });

                        if let Some(meters) = new_meters {
                            self.settings.menu_bar = meters;
                            self.persist_settings();
                        }
                        if let Some(hid) = toggle_host {
                            if self.expanded_hosts.contains(&hid) {
                                self.expanded_hosts.remove(&hid);
                            } else {
                                self.expanded_hosts.insert(hid.clone());
                                if self.hosts.get(&hid).is_some_and(|h| {
                                    h.profile.is_remote() && h.telemetry_history.is_empty()
                                }) {
                                    self.ensure_remote_agent_if_needed(&hid);
                                    self.request_telemetry(&hid, TelemetryDetail::Summary);
                                }
                            }
                        }
                        if let Some((hid, rt)) = nav_req {
                            self.navigate_host_resource(hid, rt);
                        }
                        if let Some(hid) = battery_req {
                            self.show_device(hid, Panel::Battery);
                        }
                    });
            });

        if !self.collector.is_empty() {
            let active_host_id = self.pane.host_id.clone();

            egui::Panel::bottom("heft_collector_dock")
                .frame(
                    egui::Frame::new()
                        .fill(with_alpha(theme.surface, 0.92))
                        .stroke(Stroke::new(1.0_f32, theme.accent))
                        .inner_margin(egui::Margin::symmetric(12, 8)),
                )
                .show(root, |ui| {
                    ui.horizontal(|ui| {
                        badge(
                            ui,
                            &format!(tr!(collector_fmt), self.collector.len()),
                            with_alpha(theme.accent, 0.25),
                            theme.accent,
                        );
                        ui.label(
                            RichText::new(format!(
                                tr!(collected_fmt),
                                actions::total_size(&self.collector)
                            ))
                            .size(12.5)
                            .strong()
                            .color(theme.text),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if self.settings.allow_permanent_delete
                                && pill_button(
                                    ui,
                                    ui.scope_id().with("col_perm_del"),
                                    tr!(delete_permanently),
                                    false,
                                    PillStyle::Danger,
                                    &theme,
                                )
                                .clicked()
                            {
                                self.request_removal(&active_host_id, RemovalMode::Permanent);
                            }

                            if pill_button(
                                ui,
                                ui.scope_id().with("col_trash"),
                                tr!(move_to_trash),
                                false,
                                PillStyle::Primary,
                                &theme,
                            )
                            .clicked()
                            {
                                self.request_removal(&active_host_id, RemovalMode::Trash);
                            }

                            if ui.button(tr!(clear)).clicked() {
                                self.collector.clear();
                            }
                        });
                    });

                    let mut remove_idx = None;
                    egui::ScrollArea::horizontal()
                        .id_salt("collector_chips")
                        .max_height(30.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for (idx, item) in self.collector.iter().enumerate() {
                                    let name = item.path.rsplit('/').next().unwrap_or(&item.path);
                                    let size = actions::total_size(std::slice::from_ref(item));
                                    let label = format!("{name} · {size}  ×");
                                    let chip = chip_button(ui, &label, theme.accent, &theme);
                                    if chip.on_hover_text(&item.path).clicked() {
                                        remove_idx = Some(idx);
                                    }
                                }
                            });
                        });
                    if let Some(rm) = remove_idx {
                        self.collector.remove(rm);
                    }
                });
        }

        if self.inspector_shown(ctx) && self.pane.has_inspector() {
            let host_id = self.pane.host_id.clone();
            let mut edit = TelemetryAction::None;
            egui::Panel::right("heft_inspector_panel")
                .resizable(true)
                .default_size(INSPECTOR_WIDTH)
                .min_size(220.0)
                .frame(
                    egui::Frame::new()
                        .fill(with_alpha(theme.surface, 0.5))
                        .inner_margin(egui::Margin::same(8)),
                )
                .show(root, |ui| {
                    if let Some(host) = self.hosts.get(&host_id) {
                        let browse = self.browse.get(&host_id).filter(|_| self.browse_visible());
                        let selected = browse.map(|browse| {
                            let path = browse.cursor.as_deref().filter(|key| key.starts_with('/'));
                            path.unwrap_or(browse.folder.as_str())
                        });
                        edit = render_inspector(
                            ui,
                            &self.pane,
                            host,
                            crate::views::inspector::LensFocus {
                                engine: self.lenses_for(&host_id),
                                path: selected,
                                group: browse.and_then(BrowseState::group_at_cursor),
                            },
                            &theme,
                        );
                    }
                });
            self.handle_telemetry_action(&host_id, edit);
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::TRANSPARENT)
                    .inner_margin(egui::Margin::same(8)),
            )
            .show(root, |ui| {
                self.render_main_content(ui, &theme);
            });

        self.render_path_popup(ctx);
        self.render_mark_editor(ctx, &theme);
        self.render_modals(ctx, &theme);
        paint_lens_drag_ghost(ctx, &theme);

        let mut undo_clicked = false;
        if !self.toasts.is_empty() {
            egui::Area::new(egui::Id::unique("heft_toasts"))
                .order(egui::Order::Tooltip)
                .anchor(egui::Align2::CENTER_BOTTOM, Vec2::new(0.0, -72.0))
                .show(ctx, |ui| {
                    for toast in &self.toasts {
                        let col = if toast.is_error {
                            theme.danger
                        } else {
                            theme.ok
                        };
                        egui::Frame::new()
                            .fill(theme.surface)
                            .stroke(Stroke::new(1.2_f32, col))
                            .corner_radius(cr(8.0))
                            .inner_margin(egui::Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let text = RichText::new(&toast.text).size(12.5);
                                    ui.label(text.color(theme.text));
                                    if toast.can_undo
                                        && ui.button(with_shortcut(ui, tr!(undo), Key::Z)).clicked()
                                    {
                                        undo_clicked = true;
                                    }
                                });
                            });
                    }
                });
        }
        if undo_clicked {
            self.undo_last();
        }
    }
}

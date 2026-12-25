use heft_core::HostId;
use heft_core::resources::TelemetryDetail;
mod actions;
mod files;
use crate::files::FilesState;
use crate::settings::{AppSettings, default_settings_path, load_settings, save_settings};
use crate::state::{
    AddExclusionModal, AddRuleModal, AddSshModal, ChangeModeState, CollectorItem,
    CommandPaletteState, ConfirmDeleteModal, ConfirmKillModal, DiskSubPage, HostRuntimeState,
    LensStudioState, NewDimensionModal, PaneState, ResourceTab, RouteMode, SaveSnapshotModal,
    SettingsSection, TelemetrySubPage, ToastMessage, latest_disk_snapshot, paint_lens_drag_ghost,
    rebuild_diff_vtree, rebuild_pane_disk_tree, rebuild_pane_process_tree,
};
use crate::undo::UndoHistory;
use crate::views::changes::{ChangesAction, render_changes_view};
use crate::views::cleanup::{CleanupAction, render_cleanup_view};
use crate::views::disk_view::{DiskViewAction, render_disk_view};
use crate::views::inspector::{InspectorAction, render_inspector};
use crate::views::lenses::{LensesStudioAction, render_lenses_studio};
use crate::views::overview::{OverviewAction, render_overview};
use crate::views::route_bar::{RouteBarAction, render_route_bar};
use crate::views::settings::{SettingsAction, render_settings_view};
use crate::views::snapshot_strip::{SnapshotStripAction, render_snapshot_strip};
use crate::views::telemetry::{render_telemetry_cleanup_view, render_telemetry_view};
pub(crate) use actions::AuthorizedAction;
use eframe::egui::{self, Align2, CursorIcon, Key, Modifiers, RichText, Sense, Stroke, Vec2};
use heft_application::{
    ScanChange, ScanFailure, SnapshotSlot, WorkerCommand, WorkerEvent, WorkerHandle, spawn_worker,
};
use heft_core::action::RemovalMode;
use heft_core::format::{expand_home, format_bytes};

use heft_core::snapshot::{ChangeResource, HostSnapshot, SnapshotScope};
use heft_lenses::{
    DimensionDef, DimensionPolicy, LensConfig, LensEngine, LensViewDef, ProcessMetric,
    ResourceKind, starter_config,
};
use heft_remote::AgentStatus;
use heft_remote::{HostKind, HostProfile, load_hosts_with_discovery, save_custom_hosts};

use heft_ui::tr;

use heft_ui::{
    IconKind, PillStyle, Theme, ThemeKind, apply_theme, badge, configure_fonts, cr, icon_button,
    icon_pill_button, paint_icon, pill_button, sidebar_nav_row, theme_for, vgradient, with_alpha,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use std::time::{Duration, Instant};

pub struct HeftApp {
    settings_path: PathBuf,
    settings: AppSettings,
    settings_section: SettingsSection,
    lens_path: PathBuf,
    lens_cfg: LensConfig,
    engine: Arc<LensEngine>,
    files: FilesState,
    path_popup: Option<files::PathPopup>,
    hosts_order: Vec<HostId>,
    hosts: HashMap<HostId, HostRuntimeState>,
    expanded_hosts: HashSet<HostId>,
    host_scan_paths: HashMap<HostId, String>,
    pane: PaneState,
    collector: Vec<CollectorItem>,
    show_inspector: bool,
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
    change: ChangeModeState,
    live_scan_seq: u64,
    auto_disk_snapshot: Option<String>,
}

const TOAST_LIFETIME: Duration = Duration::from_secs(5);
const UNDO_TOAST_LIFETIME: Duration = Duration::from_secs(12);

impl HeftApp {
    pub fn new(cc: &eframe::CreationContext<'_>, initial_path: Option<PathBuf>) -> Self {
        let home = dirs::home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".into());
        let settings_path = default_settings_path();
        let settings = load_settings(&settings_path);
        let lens_path = settings.resolved_lenses_path();
        let engine = LensEngine::load_or_default(&lens_path, &home)
            .unwrap_or_else(|_| LensEngine::new(starter_config(&home)).unwrap());
        let lens_cfg = engine.config().clone();

        let profiles = load_hosts_with_discovery(
            &settings.resolved_hosts_path(),
            settings.auto_discover_ssh_config,
        );
        let ctx = cc.egui_ctx.clone();
        let worker = spawn_worker(
            profiles.clone(),
            settings.resolved_snapshots_dir(),
            settings.resolved_hub_url(),
            move || ctx.request_repaint(),
        );

        let mut hosts_order = Vec::new();
        let mut hosts = HashMap::new();
        let mut host_scan_paths = HashMap::new();
        for p in profiles {
            if settings.host_visible(&p.id) {
                hosts_order.push(p.id.clone());
            }
            host_scan_paths.insert(p.id.clone(), p.default_scan_path());
            hosts.insert(p.id.clone(), HostRuntimeState::new(p));
        }

        let local_profile = hosts[&HostId::LOCAL].profile.clone();
        let mut pane = PaneState::new(&local_profile);
        pane.resource_tab = settings.default_tab;
        pane.disk_view_mode = settings.default_disk_view;
        if !settings.default_scan_path.trim().is_empty() {
            pane.scan_path_input = settings.default_scan_path.clone();
            host_scan_paths.insert(HostId::LOCAL, settings.default_scan_path.clone());
        }
        let explicit_path = initial_path.is_some();
        if let Some(p) = initial_path {
            let s = p.to_string_lossy().into_owned();
            pane.scan_path_input = s.clone();
            pane.resource_tab = ResourceTab::Disk;
            pane.disk_sub_page = DiskSubPage::Explore;
            host_scan_paths.insert(HostId::LOCAL, s);
        }

        configure_fonts(&cc.egui_ctx);
        let theme = theme_for(settings.theme);
        apply_theme(&cc.egui_ctx, &theme);

        let _ = worker.tx.send(WorkerCommand::ListSnapshots);

        let mut expanded_hosts = HashSet::new();
        expanded_hosts.insert(HostId::LOCAL);

        let show_inspector = settings.show_inspector_on_startup;
        let mut app = Self {
            settings_path,
            settings,
            settings_section: SettingsSection::General,
            lens_path,
            lens_cfg,
            engine: Arc::new(engine),
            files: FilesState::new(home),
            path_popup: None,
            hosts_order,
            hosts,
            expanded_hosts,
            host_scan_paths,
            pane,
            collector: Vec::new(),
            show_inspector,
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
            change: ChangeModeState::default(),
            live_scan_seq: 0,
            auto_disk_snapshot: None,
        };

        app.poll_active_hosts_periodically();
        if explicit_path {
            let p = app.pane.scan_path_input.clone();
            app.start_scan(&HostId::LOCAL, &p);
        }

        app
    }

    fn modal_open(&self) -> bool {
        self.palette.open
            || self.add_ssh.open
            || self.save_snap_modal.open
            || self.new_dim_modal.open
            || self.add_rule_modal.open
            || self.add_excl_modal.open
            || self.confirm_delete.is_some()
            || self.confirm_kill.is_some()
    }

    fn theme(&self) -> Theme {
        theme_for(self.settings.theme)
    }

    fn navigate_host_resource(&mut self, hid: HostId, tab: ResourceTab) {
        let prev_hid = self.pane.host_id.clone();
        self.host_scan_paths
            .insert(prev_hid.clone(), self.pane.scan_path_input.clone());

        if prev_hid != hid {
            let Some(host) = self.hosts.get(&hid) else {
                return;
            };
            let saved_path = self
                .host_scan_paths
                .get(&hid)
                .cloned()
                .unwrap_or_else(|| host.profile.default_scan_path());
            self.pane.host_id = hid.clone();
            self.pane.scan_path_input = saved_path;
            self.pane.pinned_sample = None;
            self.pane.selected_pid = None;
            self.pane.selected_row = None;
            self.expanded_hosts.insert(hid.clone());
            if hid != HostId::LOCAL && self.pane.disk_sub_page == DiskSubPage::Files {
                self.pane.disk_sub_page = DiskSubPage::Explore;
            }
            self.rebuild_pane_for_host(&hid);
            self.ensure_remote_agent_if_needed(&hid);
            self.request_telemetry(&hid, Self::detail_for(tab));
        }

        self.enter_resource_tab(tab);
        self.maybe_open_saved_disk();
        if self.pane.is_in_changes() {
            self.sync_changes_context();
        }
    }

    fn maybe_open_saved_disk(&mut self) {
        if self.pane.resource_tab != ResourceTab::Disk || self.auto_disk_snapshot.is_some() {
            return;
        }
        let hid = self.pane.host_id.clone();
        let Some(host) = self.hosts.get_mut(&hid) else {
            return;
        };
        if !host.wants_saved_disk() {
            return;
        }
        let Some(meta) = latest_disk_snapshot(&self.change.snapshots, &hid) else {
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

    fn enter_resource_tab(&mut self, tab: ResourceTab) {
        if tab == self.pane.resource_tab {
            return;
        }
        self.pane.switch_resource(tab);
        if self.pane.carried_focus.is_some() {
            self.pane.show_route();
        }
        let Some(host) = self.hosts.get(&self.pane.host_id) else {
            return;
        };
        match tab {
            ResourceTab::Disk if self.pane.carried_focus.is_some() => {
                if let Some(tree) = host.scan.tree().cloned() {
                    rebuild_pane_disk_tree(&mut self.pane, &tree, &self.engine);
                }
            }
            ResourceTab::Cpu | ResourceTab::Memory => {
                let metric = if tab == ResourceTab::Memory {
                    ProcessMetric::Memory
                } else {
                    ProcessMetric::Cpu
                };
                if let Some(snap) = host.telemetry_history.latest() {
                    let procs = snap.processes.clone();
                    rebuild_pane_process_tree(&mut self.pane, &procs, &self.engine, metric);
                }
            }
            _ => {}
        }
    }

    fn sync_changes_context(&mut self) {
        self.change.live_host_id = self.pane.host_id.clone();
        self.change.resource = match self.pane.resource_tab {
            ResourceTab::Cpu => ChangeResource::Cpu,
            ResourceTab::Memory => ChangeResource::Memory,
            _ => ChangeResource::Disk,
        };
        self.change.last_diff_pair = None;
        self.maybe_dispatch_diff();
    }

    fn open_save_snapshot_modal(&mut self, scope: SnapshotScope) {
        let hid = self.pane.host_id.clone();
        let (has_disk, has_tel) = self.hosts.get(&hid).map_or((false, false), |h| {
            (
                h.scan.live_disk().is_some(),
                !h.telemetry_history.is_empty(),
            )
        });
        self.save_snap_modal = SaveSnapshotModal {
            open: true,
            label: String::new(),
            include_disk: scope.has_disk && has_disk,
            include_cpu: scope.has_cpu && has_tel,
            include_memory: scope.has_memory && has_tel,
        };
    }

    fn persist_settings(&mut self) {
        if let Err(err) = save_settings(&self.settings_path, &self.settings) {
            self.push_toast(format!(tr!(failed_saving_settings_fmt), err = err), true);
        }
    }

    fn assign_path_to_mark(&mut self, dimension: String, mark: String, pattern: String) {
        let Some(dim) = self
            .lens_cfg
            .dimensions
            .iter_mut()
            .find(|d| d.dimension == dimension)
        else {
            return;
        };
        let home = &self.lens_cfg.home;
        dim.clear_path(&expand_home(&pattern, home), home);
        dim.marks
            .entry(mark.clone())
            .or_default()
            .push(pattern.clone());
        self.studio.dirty = true;
        self.recompile_lenses();
        if self.settings.auto_save_lens_rules {
            if let Err(err) = self.engine.save(&self.lens_path) {
                self.push_toast(
                    format!(tr!(added_rule_but_failed_saving_yaml_fmt), err = err),
                    true,
                );
            } else {
                self.studio.dirty = false;
            }
        }
        self.push_toast(
            format!(
                tr!(categorized_fmt),
                dimension = dimension,
                mark = mark,
                pattern = pattern
            ),
            false,
        );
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

    fn start_scan(&mut self, host_id: &HostId, path: &str) {
        self.ensure_remote_agent_if_needed(host_id);
        let Some(host) = self.hosts.get_mut(host_id) else {
            return;
        };
        host.last_error = None;
        if let Err(failure) = host.scan.start(
            &self.worker,
            path,
            self.settings.to_scan_options(),
            &self.lens_cfg,
        ) {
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
            format!(tr!(scan_error_fmt), host_id = host_id, message = message),
            true,
        );
    }

    fn rebuild_pane_for_host(&mut self, host_id: &HostId) {
        let Some(host) = self.hosts.get(host_id) else {
            return;
        };
        if &self.pane.host_id != host_id {
            return;
        }
        let disk_tree = host.scan.tree().cloned();
        let latest_procs = host.telemetry_history.latest().map(|s| s.processes.clone());

        if let Some(ref tree) = disk_tree {
            rebuild_pane_disk_tree(&mut self.pane, tree, &self.engine);
        }
        if let Some(ref procs) = latest_procs {
            let metric = if self.pane.resource_tab == ResourceTab::Memory {
                ProcessMetric::Memory
            } else {
                ProcessMetric::Cpu
            };
            rebuild_pane_process_tree(&mut self.pane, procs, &self.engine, metric);
        }
    }

    fn save_active_host_snapshot(&mut self, label: String, scope: SnapshotScope) {
        let host_id = self.pane.host_id.clone();
        let Some(host) = self.hosts.get(&host_id) else {
            return;
        };
        let disk = if scope.has_disk {
            let Some(tree) = host.scan.live_disk() else {
                self.push_toast(tr!(require_live_scan), true);
                return;
            };
            Some(tree.clone())
        } else {
            None
        };
        let want_tel = scope.has_cpu || scope.has_memory;
        let telemetry = if want_tel {
            host.telemetry_history.latest().cloned()
        } else {
            None
        };
        if disk.is_none() && telemetry.is_none() {
            self.push_toast(tr!(no_disk_scan_or_live_cpu_memory_telemetry), true);
            return;
        }
        let telemetry_history = if want_tel && self.settings.snapshot_include_history {
            host.telemetry_history.iter().cloned().collect()
        } else {
            Vec::new()
        };
        self.change.is_saving_snapshot = true;
        let _ = self.worker.tx.send(WorkerCommand::SaveSnapshot {
            host_id,
            host_name: host.profile.label.clone(),
            label,
            disk,
            telemetry: telemetry.map(Box::new),
            telemetry_history,
            scope,
            max_nodes: self.settings.snapshot_max_nodes,
        });
    }

    fn maybe_dispatch_diff(&mut self) {
        let Some(ref baseline_id) = self.change.baseline_id else {
            return;
        };
        let Some(before) = self
            .change
            .baseline_snapshot
            .as_ref()
            .filter(|s| &s.meta.id == baseline_id)
            .cloned()
        else {
            return;
        };

        let (after, after_key): (Option<Arc<HostSnapshot>>, String) = match &self.change.target_id {
            Some(tid) => (
                self.change
                    .target_snapshot
                    .as_ref()
                    .filter(|s| &s.meta.id == tid)
                    .cloned(),
                tid.clone(),
            ),
            None => {
                let hid = self.change.live_host_id.clone();
                if let Some(h) = self.hosts.get(&hid) {
                    let disk_opt = h.scan.live_disk().map(Arc::as_ref);
                    let tel_opt = h.telemetry_history.latest().cloned();
                    if disk_opt.is_some() || tel_opt.is_some() {
                        let live_scope = SnapshotScope::from_parts(
                            disk_opt.is_some() && before.meta.includes_disk(),
                            tel_opt.is_some(),
                            tel_opt.is_some(),
                        );
                        let live = Arc::new(HostSnapshot::capture(
                            h.profile.id.clone(),
                            &h.profile.label,
                            tr!(live_current_state),
                            heft_core::snapshot::CaptureData {
                                disk: disk_opt,
                                telemetry: tel_opt,
                                telemetry_history: vec![],
                            },
                            live_scope,
                            self.settings.snapshot_max_nodes,
                        ));
                        let tel_tick = if !before.meta.includes_disk() {
                            h.telemetry_history.len()
                        } else {
                            0
                        };
                        (
                            Some(live),
                            format!(tr!(live_fmt), hid, self.live_scan_seq, tel_tick),
                        )
                    } else {
                        (None, String::new())
                    }
                } else {
                    (None, String::new())
                }
            }
        };

        let Some(after) = after else {
            return;
        };
        let pair = (before.meta.id.clone(), after_key);
        if self.change.last_diff_pair.as_ref() == Some(&pair) {
            return;
        }
        self.change.last_diff_pair = Some(pair.clone());
        self.change.is_computing_diff = true;
        let _ = self.worker.tx.send(WorkerCommand::ComputeDiff {
            pair,
            before,
            after,
        });
    }

    fn recompile_lenses(&mut self) {
        match LensEngine::new(self.lens_cfg.clone()) {
            Ok(engine) => {
                self.engine = Arc::new(engine);
                for rows in &mut self.pane.process_rows {
                    rows.forget_marks();
                }
                let ids = self.hosts_order.clone();
                for id in ids {
                    self.rebuild_pane_for_host(&id);
                    if let Some(host) = self.hosts.get(&id) {
                        host.scan.refresh_audit(&self.worker, &self.lens_cfg);
                    }
                }
                rebuild_diff_vtree(&mut self.change, &self.engine);
            }
            Err(err) => {
                self.push_toast(format!(tr!(lens_rule_error_fmt), err = err), true);
            }
        }
    }

    fn ensure_remote_agent_if_needed(&mut self, host_id: &HostId) {
        if !self.settings.auto_provision_remote_agent {
            return;
        }
        if let Some(h) = self.hosts.get_mut(host_id)
            && h.profile.is_remote()
            && matches!(h.agent_status, AgentStatus::Unknown)
        {
            h.agent_status = AgentStatus::Installing(tr!(connecting).into());
            let _ = self.worker.tx.send(WorkerCommand::EnsureAgent {
                host_id: host_id.clone(),
            });
        }
    }

    fn refresh_open_changes(&mut self) {
        if self.pane.is_in_changes() {
            self.maybe_dispatch_diff();
        }
    }

    fn drain_worker_events(&mut self) {
        while let Ok(evt) = self.worker.rx.try_recv() {
            match evt {
                WorkerEvent::CheckingAgent { host_id } => {
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.agent_status = AgentStatus::Installing(tr!(checking_remote_host).into());
                    }
                }
                WorkerEvent::AgentStatusUpdate { host_id, status } => {
                    let msg = match &status {
                        AgentStatus::Ready(_) => {
                            Some(format!(tr!(heft_agent_ready_on_fmt), host_id = host_id))
                        }
                        AgentStatus::Fallback(reason) => Some(format!("{host_id}: {reason}")),
                        _ => None,
                    };
                    let is_err = matches!(status, AgentStatus::Fallback(_));
                    let finished = is_err || matches!(status, AgentStatus::Ready(_));
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.agent_status = status;
                    }
                    if finished {
                        self.request_telemetry(&host_id, self.poll_detail(&host_id));
                    }
                    if let Some(text) = msg {
                        self.push_toast(text, is_err);
                    }
                }
                WorkerEvent::Scan { host_id, update } => {
                    let change = self
                        .hosts
                        .get_mut(&host_id)
                        .and_then(|host| host.scan.apply(update));
                    match change {
                        Some(ScanChange::Preview) => self.rebuild_pane_for_host(&host_id),
                        Some(ScanChange::Completed) => {
                            self.rebuild_pane_for_host(&host_id);
                            self.live_scan_seq = self.live_scan_seq.wrapping_add(1);
                            self.change.last_diff_pair = None;
                            self.refresh_open_changes();
                            self.push_toast(
                                format!(tr!(scan_complete_on_fmt), host_id = host_id),
                                false,
                            );
                        }
                        Some(ScanChange::Failed(failure)) => {
                            self.show_scan_failure(&host_id, failure)
                        }
                        None => {}
                    }
                }
                WorkerEvent::TelemetryUpdate {
                    host_id,
                    snapshot,
                    used_agent,
                } => {
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.poll_in_flight = false;
                        h.telemetry_history.push(snapshot);
                        h.telemetry_used_agent = used_agent;
                        h.last_error = None;
                    }
                    if self.pane.is_in_changes()
                        && self.change.target_id.is_none()
                        && self.change.live_host_id == host_id
                        && self
                            .change
                            .baseline_snapshot
                            .as_ref()
                            .is_some_and(|s| !s.meta.includes_disk())
                    {
                        self.refresh_open_changes();
                    }
                }
                WorkerEvent::TelemetryError { host_id, message } => {
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.poll_in_flight = false;
                        h.last_error = Some(message.clone());
                    }
                }
                WorkerEvent::Browsed { ticket, rows } => self.files.receive(ticket, rows),
                WorkerEvent::DupeScanComplete { host_id, report } => {
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.dupe_scanning = false;
                        h.dupes = Some(report);
                    }
                    self.push_toast(
                        format!(tr!(duplicate_scan_finished_on_fmt), host_id = host_id),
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
                WorkerEvent::ActionComplete { host_id, outcome } => {
                    self.finish_action(host_id, outcome)
                }
                WorkerEvent::SnapshotsListed(list) => {
                    self.change.snapshots = list;
                    self.maybe_open_saved_disk();
                    if let Some(ref bid) = self.change.baseline_id
                        && !self.change.snapshots.iter().any(|s| &s.id == bid)
                    {
                        self.change.baseline_id = None;
                        self.change.baseline_snapshot = None;
                        self.change.diff = None;
                        self.change.diff_vtree = None;
                    }
                    if let Some(ref tid) = self.change.target_id
                        && !self.change.snapshots.iter().any(|s| &s.id == tid)
                    {
                        self.change.target_id = None;
                        self.change.target_snapshot = None;
                    }
                    if self.change.baseline_id.is_none()
                        && let Some(first) = self.change.snapshots.first()
                    {
                        let id = first.id.clone();
                        self.change.baseline_id = Some(id.clone());
                        let _ = self.worker.tx.send(WorkerCommand::LoadSnapshot {
                            id,
                            slot: SnapshotSlot::Baseline,
                        });
                    }
                }
                WorkerEvent::SnapshotSaved(meta) => {
                    self.change.is_saving_snapshot = false;
                    self.push_toast(format!(tr!(saved_snapshot_fmt), meta.label), false);
                    if self.change.baseline_id.is_none() {
                        let id = meta.id.clone();
                        self.change.baseline_id = Some(id.clone());
                        let _ = self.worker.tx.send(WorkerCommand::LoadSnapshot {
                            id,
                            slot: SnapshotSlot::Baseline,
                        });
                    } else {
                        self.refresh_open_changes();
                    }
                }
                WorkerEvent::SnapshotLoaded { slot, snapshot } => match slot {
                    SnapshotSlot::Baseline => {
                        if self.change.baseline_id.as_ref() != Some(&snapshot.meta.id) {
                            continue;
                        }
                        self.change.baseline_snapshot = Some(snapshot);
                        self.change.last_diff_pair = None;
                        self.refresh_open_changes();
                    }
                    SnapshotSlot::Target => {
                        if self.change.target_id.as_ref() != Some(&snapshot.meta.id) {
                            continue;
                        }
                        self.change.target_snapshot = Some(snapshot);
                        self.change.last_diff_pair = None;
                        self.refresh_open_changes();
                    }
                    SnapshotSlot::LoadIntoDisk => {
                        let label = snapshot.meta.label.clone();
                        let automatic = self.auto_disk_snapshot.as_ref() == Some(&snapshot.meta.id);
                        if automatic {
                            self.auto_disk_snapshot = None;
                            if let Some(ref disk) = snapshot.disk
                                && let Some(host) = self.hosts.get_mut(&snapshot.meta.host_id)
                                && host.scan.tree().is_none()
                                && !host.scan.running()
                                && host.scan.inspect_saved(&snapshot)
                            {
                                let hid = snapshot.meta.host_id.clone();
                                if self.pane.host_id == hid {
                                    self.pane.scan_path_input = disk.root_path.clone();
                                }
                                self.host_scan_paths
                                    .insert(hid.clone(), disk.root_path.clone());
                                self.rebuild_pane_for_host(&hid);
                            }
                            continue;
                        }
                        if let Some(ref disk) = snapshot.disk {
                            let root = disk.root_path.clone();
                            let hid = self.pane.host_id.clone();
                            if !self
                                .hosts
                                .get_mut(&hid)
                                .is_some_and(|host| host.scan.inspect_saved(&snapshot))
                            {
                                self.push_toast(tr!(wrong_snapshot_host), true);
                                continue;
                            }
                            self.live_scan_seq = self.live_scan_seq.wrapping_add(1);
                            self.rebuild_pane_for_host(&hid);
                            self.pane.resource_tab = ResourceTab::Disk;
                            self.pane.disk_sub_page = DiskSubPage::Explore;
                            self.pane.scan_path_input = root;
                            self.push_toast(
                                format!(tr!(opened_snapshot_in_disk_view_fmt), label = label),
                                false,
                            );
                        } else {
                            self.push_toast(
                                format!(
                                    tr!(snapshot_has_cpu_memory_telemetry_only_fmt),
                                    label = label
                                ),
                                false,
                            );
                        }
                    }
                },
                WorkerEvent::SnapshotDeleted(id) => {
                    if self.change.baseline_id.as_deref() == Some(id.as_str()) {
                        self.change.baseline_id = None;
                        self.change.baseline_snapshot = None;
                        self.change.diff = None;
                        self.change.diff_vtree = None;
                    }
                    if self.change.target_id.as_deref() == Some(id.as_str()) {
                        self.change.target_id = None;
                        self.change.target_snapshot = None;
                    }
                    self.change.last_diff_pair = None;
                    self.push_toast(format!(tr!(deleted_snapshot_fmt), id = id), false);
                }
                WorkerEvent::SnapshotError(msg) => {
                    self.auto_disk_snapshot = None;
                    self.change.is_saving_snapshot = false;
                    self.change.is_computing_diff = false;
                    self.push_toast(format!(tr!(snapshot_error_fmt), msg = msg), true);
                }
                WorkerEvent::DiffComputed(pair, diff) => {
                    if self.change.last_diff_pair.as_ref() != Some(&pair) {
                        continue;
                    }
                    self.change.is_computing_diff = false;
                    self.change.diff = Some(diff);
                    rebuild_diff_vtree(&mut self.change, &self.engine);
                }
            }
        }
    }

    fn detail_for(tab: ResourceTab) -> TelemetryDetail {
        match tab {
            ResourceTab::HostDashboard | ResourceTab::Cpu | ResourceTab::Memory => {
                TelemetryDetail::Full
            }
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

    fn request_telemetry(&mut self, id: &HostId, detail: TelemetryDetail) {
        let Some(host) = self.hosts.get_mut(id) else {
            return;
        };
        if host.poll_in_flight || matches!(host.agent_status, AgentStatus::Installing(_)) {
            return;
        }
        if self
            .worker
            .tx
            .send(WorkerCommand::PollTelemetry {
                host_id: id.clone(),
                detail,
            })
            .is_ok()
        {
            host.poll_in_flight = true;
            host.last_poll = Some((Instant::now(), detail));
        }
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
        (contacted && host.last_error.is_none()).then_some(Duration::from_secs(30))
    }

    fn poll_active_hosts_periodically(&mut self) -> Option<Duration> {
        let mut due = Vec::new();
        let mut next_poll: Option<Duration> = None;
        for (id, host) in &self.hosts {
            if host.poll_in_flight {
                continue;
            }
            let Some(interval) = self.poll_interval(id, host) else {
                continue;
            };
            let detail = self.poll_detail(id);
            let remaining = host.last_poll.map_or(Duration::ZERO, |(at, previous)| {
                let needs_detail =
                    detail == TelemetryDetail::Full && previous == TelemetryDetail::Summary;
                if needs_detail {
                    Duration::ZERO
                } else {
                    interval.saturating_sub(at.elapsed())
                }
            });
            if remaining.is_zero() {
                due.push((id.clone(), detail));
            } else {
                next_poll = Some(next_poll.map_or(remaining, |next| next.min(remaining)));
            }
        }
        for (id, detail) in due {
            self.request_telemetry(&id, detail);
        }
        next_poll
    }

    fn apply_saved_view(&mut self, view_name: &str) {
        let Some(view) = self
            .lens_cfg
            .views
            .iter()
            .find(|v| v.name == view_name)
            .cloned()
        else {
            return;
        };
        self.pane.route_mode = RouteMode::Lens(view.route.clone());
        self.pane.active_saved_view = Some(view.name.clone());
        self.pane.reset_route_focus();
        self.pane.show_route();
        match view.resource {
            ResourceKind::Disk => {
                self.pane.resource_tab = ResourceTab::Disk;
                self.pane.disk_sub_page = DiskSubPage::Explore;
            }
            ResourceKind::Cpu => {
                self.pane.resource_tab = ResourceTab::Cpu;
                self.pane.cpu_sub_page = TelemetrySubPage::Live;
            }
            ResourceKind::Memory => {
                self.pane.resource_tab = ResourceTab::Memory;
                self.pane.mem_sub_page = TelemetrySubPage::Live;
            }
        }
        let host_id = self.pane.host_id.clone();
        self.rebuild_pane_for_host(&host_id);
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
                let mut pane = std::mem::replace(&mut self.pane, PaneState::placeholder());

                match pane.resource_tab {
                    ResourceTab::Overview | ResourceTab::HostDashboard => {
                        let scope = if pane.resource_tab == ResourceTab::HostDashboard {
                            None
                        } else {
                            Some(self.hosts_order.as_slice())
                        };
                        match render_overview(
                            ui,
                            scope,
                            &self.hosts,
                            &host_id,
                            &self.change.snapshots,
                            &self.lens_cfg,
                            theme,
                        ) {
                            OverviewAction::None => {}
                            OverviewAction::JumpTo {
                                host_id: target_hid,
                                tab,
                            } => {
                                self.pane = pane;
                                self.navigate_host_resource(target_hid, tab);
                                return;
                            }
                            OverviewAction::OpenHostChanges {
                                host_id: target_hid,
                                tab,
                            } => {
                                match tab {
                                    ResourceTab::Cpu => {
                                        pane.cpu_sub_page = TelemetrySubPage::Changes
                                    }
                                    ResourceTab::Memory => {
                                        pane.mem_sub_page = TelemetrySubPage::Changes
                                    }
                                    _ => pane.disk_sub_page = DiskSubPage::Changes,
                                }
                                self.pane = pane;
                                self.navigate_host_resource(target_hid, tab);
                                return;
                            }
                            OverviewAction::StartScan {
                                host_id: target_hid,
                                path,
                            } => {
                                pane.disk_sub_page = DiskSubPage::Explore;
                                self.pane = pane;
                                self.navigate_host_resource(target_hid.clone(), ResourceTab::Disk);
                                self.start_scan(&target_hid, &path);
                                return;
                            }
                            OverviewAction::PollHost(target_hid) => {
                                self.ensure_remote_agent_if_needed(&target_hid);
                                self.request_telemetry(
                                    &target_hid,
                                    Self::detail_for(pane.resource_tab),
                                );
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
                                self.open_save_snapshot_modal(SnapshotScope::all());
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
                        let host_label = self
                            .hosts
                            .get(&host_id)
                            .map(|h| h.profile.label.clone())
                            .unwrap_or_else(|| host_id.to_string());
                        let clean_count = self
                            .hosts
                            .get(&host_id)
                            .map_or(0, |h| h.scan.cleanables().len());

                        ui.horizontal(|ui| {
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                            paint_icon(ui.painter(), ir, IconKind::Disk, theme.accent, 1.5);
                            ui.label(
                                RichText::new(format!(tr!(disk_fmt), host_label = host_label))
                                    .size(16.0)
                                    .strong()
                                    .color(theme.text),
                            );
                            ui.separator();
                            let cleanup_lbl = if clean_count > 0 {
                                format!(tr!(cleanup_fmt), clean_count = clean_count)
                            } else {
                                tr!(cleanup).to_string()
                            };
                            for (sub, icon, lbl) in [
                                (DiskSubPage::Files, IconKind::Folder, tr!(files).to_string()),
                                (
                                    DiskSubPage::Explore,
                                    IconKind::Disk,
                                    tr!(explore).to_string(),
                                ),
                                (DiskSubPage::Cleanup, IconKind::Cleanup, cleanup_lbl),
                                (
                                    DiskSubPage::Changes,
                                    IconKind::Diff,
                                    tr!(changes).to_string(),
                                ),
                            ] {
                                if sub == DiskSubPage::Files && host_id != HostId::LOCAL {
                                    continue;
                                }
                                if icon_pill_button(
                                    ui,
                                    ui.scope_id().with(("disk_sub", &lbl)),
                                    icon,
                                    &lbl,
                                    pane.disk_sub_page == sub,
                                    PillStyle::Subtle,
                                    theme,
                                )
                                .clicked()
                                    && pane.disk_sub_page != sub
                                {
                                    pane.disk_sub_page = sub;
                                    if sub == DiskSubPage::Changes {
                                        self.change.live_host_id = host_id.clone();
                                        self.change.resource = ChangeResource::Disk;
                                        self.change.last_diff_pair = None;
                                        self.maybe_dispatch_diff();
                                    }
                                }
                            }
                        });
                        ui.add_space(6.0);

                        match pane.disk_sub_page {
                            DiskSubPage::Files => self.render_files_page(ui, theme),
                            DiskSubPage::Explore => {
                                if self.hosts.contains_key(&host_id) {
                                    self.render_route_bar_for_pane(ui, &mut pane, theme);
                                    ui.add_space(6.0);
                                    let snap_act = render_snapshot_strip(
                                        ui,
                                        &self.change.snapshots,
                                        &host_id,
                                        Some(ChangeResource::Disk),
                                        theme,
                                    );
                                    self.handle_snapshot_strip_action(
                                        snap_act, &mut pane, &host_id,
                                    );
                                    ui.add_space(6.0);

                                    if let Some(host) = self.hosts.get(&host_id) {
                                        match render_disk_view(
                                            ui,
                                            &mut pane,
                                            host,
                                            &self.engine,
                                            theme,
                                        ) {
                                            DiskViewAction::None => {}
                                            DiskViewAction::CollectPath { path, bytes } => {
                                                self.add_to_collector(&host_id, path, bytes);
                                            }
                                            DiskViewAction::OpenMenu { path, bytes } => {
                                                self.open_path_popup(&host_id, path, bytes);
                                            }
                                            DiskViewAction::StartScan(path) => {
                                                self.host_scan_paths
                                                    .insert(host_id.clone(), path.clone());
                                                self.start_scan(&host_id, &path);
                                            }
                                            DiskViewAction::CancelScan => {
                                                if let Some(h) = self.hosts.get_mut(&host_id) {
                                                    h.scan.cancel();
                                                }
                                            }
                                            DiskViewAction::AssignPathToMark {
                                                dimension,
                                                mark,
                                                pattern,
                                            } => {
                                                self.assign_path_to_mark(dimension, mark, pattern);
                                            }
                                        }
                                    }
                                }
                            }
                            DiskSubPage::Cleanup => {
                                if let Some(host) = self.hosts.get(&host_id) {
                                    match render_cleanup_view(ui, &mut pane, host, theme) {
                                        CleanupAction::None => {}
                                        CleanupAction::CollectItem { path, bytes } => {
                                            self.add_to_collector(&host_id, path, bytes);
                                        }
                                        CleanupAction::CollectMany(items) => {
                                            let local = host_id == HostId::LOCAL;
                                            let count = if local { items.len() } else { 1 };
                                            for (p, b) in items.into_iter().take(count) {
                                                self.add_to_collector(&host_id, p, b);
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
                            DiskSubPage::Changes => {
                                self.render_resource_changes(
                                    ui,
                                    &mut pane,
                                    &host_id,
                                    ChangeResource::Disk,
                                    theme,
                                );
                            }
                        }
                    }
                    ResourceTab::Cpu | ResourceTab::Memory => {
                        let is_cpu = pane.resource_tab == ResourceTab::Cpu;
                        let host_label = self
                            .hosts
                            .get(&host_id)
                            .map(|h| h.profile.label.clone())
                            .unwrap_or_else(|| host_id.to_string());
                        let (res_title, res_icon, change_res, cur_sub) = if is_cpu {
                            (
                                tr!(cpu),
                                IconKind::Cpu,
                                ChangeResource::Cpu,
                                pane.cpu_sub_page,
                            )
                        } else {
                            (
                                tr!(memory),
                                IconKind::Memory,
                                ChangeResource::Memory,
                                pane.mem_sub_page,
                            )
                        };

                        ui.horizontal(|ui| {
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                            paint_icon(ui.painter(), ir, res_icon, theme.accent, 1.5);
                            ui.label(
                                RichText::new(format!("{host_label} / {res_title}"))
                                    .size(16.0)
                                    .strong()
                                    .color(theme.text),
                            );
                            ui.separator();
                            for (sub, icon, lbl) in [
                                (TelemetrySubPage::Live, res_icon, tr!(live)),
                                (TelemetrySubPage::Cleanup, IconKind::Cleanup, tr!(cleanup)),
                                (TelemetrySubPage::Changes, IconKind::Diff, tr!(changes)),
                            ] {
                                if icon_pill_button(
                                    ui,
                                    ui.scope_id().with(("tel_sub", res_title, lbl)),
                                    icon,
                                    lbl,
                                    cur_sub == sub,
                                    PillStyle::Subtle,
                                    theme,
                                )
                                .clicked()
                                    && cur_sub != sub
                                {
                                    if is_cpu {
                                        pane.cpu_sub_page = sub;
                                    } else {
                                        pane.mem_sub_page = sub;
                                    }
                                    if sub == TelemetrySubPage::Changes {
                                        self.change.live_host_id = host_id.clone();
                                        self.change.resource = change_res;
                                        self.change.last_diff_pair = None;
                                        self.maybe_dispatch_diff();
                                    }
                                }
                            }
                        });
                        ui.add_space(6.0);

                        let active_sub = if is_cpu {
                            pane.cpu_sub_page
                        } else {
                            pane.mem_sub_page
                        };
                        match active_sub {
                            TelemetrySubPage::Live => {
                                if self.hosts.contains_key(&host_id) {
                                    self.render_route_bar_for_pane(ui, &mut pane, theme);
                                    ui.add_space(6.0);
                                    let snap_act = render_snapshot_strip(
                                        ui,
                                        &self.change.snapshots,
                                        &host_id,
                                        Some(change_res),
                                        theme,
                                    );
                                    self.handle_snapshot_strip_action(
                                        snap_act, &mut pane, &host_id,
                                    );
                                    ui.add_space(6.0);

                                    if let Some(host) = self.hosts.get(&host_id) {
                                        let action = render_telemetry_view(
                                            ui,
                                            &mut pane,
                                            host,
                                            &self.engine,
                                            theme,
                                        );
                                        self.handle_telemetry_action(&host_id, action);
                                    }
                                }
                            }
                            TelemetrySubPage::Cleanup => {
                                if let Some(host) = self.hosts.get(&host_id) {
                                    let action = render_telemetry_cleanup_view(
                                        ui, &mut pane, host, is_cpu, theme,
                                    );
                                    self.handle_telemetry_action(&host_id, action);
                                }
                            }
                            TelemetrySubPage::Changes => {
                                self.render_resource_changes(
                                    ui, &mut pane, &host_id, change_res, theme,
                                );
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
                                    self.recompile_lenses();
                                }
                                LensesStudioAction::SaveConfig => {
                                    self.recompile_lenses();
                                    match self.engine.save(&self.lens_path) {
                                        Ok(()) => {
                                            self.studio.dirty = false;
                                            self.push_toast(
                                                format!(
                                                    tr!(saved_lens_rules_to_fmt),
                                                    self.lens_path.display()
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
                                    }
                                }
                                LensesStudioAction::RecomputeAudit => {
                                    host.scan.refresh_audit(&self.worker, &self.lens_cfg);
                                }
                                LensesStudioAction::OpenNewDimensionModal => {
                                    self.new_dim_modal = NewDimensionModal {
                                        open: true,
                                        name: String::new(),
                                        question: String::new(),
                                    };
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
                        match render_settings_view(
                            ui,
                            &mut self.settings_section,
                            &mut self.settings,
                            &self.hosts_order,
                            &self.hosts,
                            theme,
                        ) {
                            SettingsAction::None => {}
                            SettingsAction::SettingsChanged => {
                                self.persist_settings();
                            }
                            SettingsAction::ThemeSelected(tk) => {
                                self.settings.theme = tk;
                                let t = theme_for(tk);
                                apply_theme(ui.ctx(), &t);
                                self.persist_settings();
                            }
                            SettingsAction::ReloadStoragePaths => {
                                self.persist_settings();
                                let snap_dir = self.settings.resolved_snapshots_dir();
                                let _ = self
                                    .worker
                                    .tx
                                    .send(WorkerCommand::SetSnapshotsDir(snap_dir));
                                let _ = self.worker.tx.send(WorkerCommand::ListSnapshots);

                                let new_lens_path = self.settings.resolved_lenses_path();
                                let home = self.lens_cfg.home.clone();
                                if let Ok(eng) = LensEngine::load_or_default(&new_lens_path, &home)
                                {
                                    self.lens_path = new_lens_path;
                                    self.lens_cfg = eng.config().clone();
                                    self.engine = Arc::new(eng);
                                    self.recompile_lenses();
                                }
                                self.push_toast(tr!(reloaded_storage_paths_snapshots), false);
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
                                    self.hosts.remove(&rm_id);
                                    self.hosts_order.retain(|id| id != &rm_id);
                                    self.host_scan_paths.remove(&rm_id);
                                    if self.settings.host_group(&rm_id).is_some() {
                                        self.settings.set_host_group(&rm_id, "");
                                        self.persist_settings();
                                    }
                                    let _ = self
                                        .worker
                                        .tx
                                        .send(WorkerCommand::UnregisterHost(rm_id.clone()));
                                    self.push_toast(
                                        format!(tr!(removed_host_fmt), rm_id = rm_id),
                                        false,
                                    );
                                }
                            }
                            SettingsAction::ProvisionHost(hid) => {
                                if let Some(h) = self.hosts.get_mut(&hid) {
                                    h.agent_status = AgentStatus::Installing(tr!(checking).into());
                                }
                                let _ = self
                                    .worker
                                    .tx
                                    .send(WorkerCommand::EnsureAgent { host_id: hid });
                            }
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
                                self.settings = AppSettings {
                                    hidden_hosts: self.settings.hidden_hosts.clone(),
                                    ..AppSettings::default()
                                };
                                let t = theme_for(self.settings.theme);
                                apply_theme(ui.ctx(), &t);
                                self.persist_settings();
                                self.push_toast(tr!(settings_reset_to_defaults), false);
                            }
                        }
                        self.expanded_hosts
                            .retain(|id| self.hosts_order.contains(id));
                        if !self.hosts_order.contains(&pane.host_id) {
                            pane = PaneState::new(&self.hosts[&HostId::LOCAL].profile);
                            pane.resource_tab = ResourceTab::Settings;
                        }
                    }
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
        let host_id = pane.host_id.clone();
        let Some(host) = self.hosts.get(&host_id) else {
            return;
        };
        let rb_act = render_route_bar(
            ui,
            pane,
            host,
            &self.lens_cfg,
            &mut self.studio.save_view_name,
            theme,
        );
        let disk_tree = host.scan.tree().cloned();
        match rb_act {
            RouteBarAction::None => {}
            RouteBarAction::RouteChanged => {
                pane.reset_route_focus();
                pane.show_route();
                if let Some(tree) = disk_tree {
                    rebuild_pane_disk_tree(pane, &tree, &self.engine);
                }
                if let Some(sample) = host.telemetry_history.latest() {
                    let metric = if pane.resource_tab == ResourceTab::Memory {
                        ProcessMetric::Memory
                    } else {
                        ProcessMetric::Cpu
                    };
                    rebuild_pane_process_tree(pane, &sample.processes, &self.engine, metric);
                }
            }
            RouteBarAction::StartScan(path) => {
                self.host_scan_paths.insert(host_id.clone(), path.clone());
                self.start_scan(&host_id, &path);
            }
            RouteBarAction::CancelScan => {
                if let Some(h) = self.hosts.get_mut(&host_id) {
                    h.scan.cancel();
                }
            }
            RouteBarAction::SaveView(name) => {
                if let RouteMode::Lens(ref route) = pane.route_mode {
                    let resource = match pane.resource_tab {
                        ResourceTab::Cpu => ResourceKind::Cpu,
                        ResourceTab::Memory => ResourceKind::Memory,
                        _ => ResourceKind::Disk,
                    };
                    self.lens_cfg.views.retain(|v| v.name != name);
                    self.lens_cfg.views.push(LensViewDef {
                        name: name.clone(),
                        description: format!(tr!(custom_route_fmt), route.arrange.join(" → ")),
                        resource,
                        route: route.clone(),
                    });
                    pane.active_saved_view = Some(name.clone());
                    self.studio.save_view_name.clear();
                    self.recompile_lenses();
                    if let Err(error) = self.engine.save(&self.lens_path) {
                        self.push_toast(error.to_string(), true);
                        return;
                    }
                    self.push_toast(format!(tr!(saved_multi_lens_view_fmt), name = name), false);
                }
            }
            RouteBarAction::ApplySavedView(name) => {
                if let Some(v) = self.lens_cfg.views.iter().find(|v| v.name == name).cloned() {
                    pane.route_mode = RouteMode::Lens(v.route);
                    pane.active_saved_view = Some(v.name);
                    pane.reset_route_focus();
                    pane.show_route();
                    if let Some(tree) = disk_tree {
                        rebuild_pane_disk_tree(pane, &tree, &self.engine);
                    }
                    if let Some(sample) = host.telemetry_history.latest() {
                        let metric = if pane.resource_tab == ResourceTab::Memory {
                            ProcessMetric::Memory
                        } else {
                            ProcessMetric::Cpu
                        };
                        rebuild_pane_process_tree(pane, &sample.processes, &self.engine, metric);
                    }
                }
            }
        }
    }

    fn handle_snapshot_strip_action(
        &mut self,
        snap_act: SnapshotStripAction,
        pane: &mut PaneState,
        host_id: &HostId,
    ) {
        let enter_changes = |p: &mut PaneState, res: ChangeResource| match res {
            ChangeResource::Cpu => p.cpu_sub_page = TelemetrySubPage::Changes,
            ChangeResource::Memory => p.mem_sub_page = TelemetrySubPage::Changes,
            ChangeResource::Disk => p.disk_sub_page = DiskSubPage::Changes,
        };
        match snap_act {
            SnapshotStripAction::None => {}
            SnapshotStripAction::OpenSaveModal(scope) => {
                let (has_disk, has_tel) = self.hosts.get(host_id).map_or((false, false), |h| {
                    (
                        h.scan.live_disk().is_some(),
                        !h.telemetry_history.is_empty(),
                    )
                });
                self.save_snap_modal = SaveSnapshotModal {
                    open: true,
                    label: String::new(),
                    include_disk: scope.has_disk && has_disk,
                    include_cpu: scope.has_cpu && has_tel,
                    include_memory: scope.has_memory && has_tel,
                };
            }
            SnapshotStripAction::CompareWithLive {
                snapshot_id,
                resource,
            } => {
                self.change.resource = resource;
                self.change.baseline_id = Some(snapshot_id.clone());
                self.change.target_id = None;
                self.change.live_host_id = host_id.clone();
                self.change.baseline_snapshot = None;
                self.change.last_diff_pair = None;
                self.change.diff = None;
                self.change.diff_vtree = None;
                let _ = self.worker.tx.send(WorkerCommand::LoadSnapshot {
                    id: snapshot_id,
                    slot: SnapshotSlot::Baseline,
                });
                enter_changes(pane, resource);
            }
            SnapshotStripAction::OpenChanges(resource) => {
                self.change.resource = resource;
                self.change.live_host_id = host_id.clone();
                enter_changes(pane, resource);
                self.maybe_dispatch_diff();
            }
        }
    }

    fn render_resource_changes(
        &mut self,
        ui: &mut egui::Ui,
        pane: &mut PaneState,
        host_id: &HostId,
        locked_resource: ChangeResource,
        theme: &Theme,
    ) {
        match render_changes_view(
            ui,
            &mut self.change,
            crate::views::changes::HostSelection {
                hosts: &self.hosts,
                hosts_order: &self.hosts_order,
                active_host_id: host_id,
            },
            locked_resource,
            &self.engine,
            theme,
        ) {
            ChangesAction::None => {}
            ChangesAction::RefreshList => {
                let _ = self.worker.tx.send(WorkerCommand::ListSnapshots);
            }
            ChangesAction::OpenSaveModal(scope) => {
                let (has_disk, has_tel) = self.hosts.get(host_id).map_or((false, false), |h| {
                    (
                        h.scan.live_disk().is_some(),
                        !h.telemetry_history.is_empty(),
                    )
                });
                self.save_snap_modal = SaveSnapshotModal {
                    open: true,
                    label: String::new(),
                    include_disk: scope.has_disk && has_disk,
                    include_cpu: scope.has_cpu && has_tel,
                    include_memory: scope.has_memory && has_tel,
                };
            }
            ChangesAction::SelectBaseline(opt) => {
                self.change.baseline_id = opt.clone();
                self.change.baseline_snapshot = None;
                self.change.last_diff_pair = None;
                self.change.diff = None;
                self.change.diff_vtree = None;
                if let Some(id) = opt {
                    let _ = self.worker.tx.send(WorkerCommand::LoadSnapshot {
                        id,
                        slot: SnapshotSlot::Baseline,
                    });
                }
            }
            ChangesAction::SelectTarget(opt) => {
                self.change.target_id = opt.clone();
                self.change.target_snapshot = None;
                self.change.last_diff_pair = None;
                if let Some(id) = opt {
                    let _ = self.worker.tx.send(WorkerCommand::LoadSnapshot {
                        id,
                        slot: SnapshotSlot::Target,
                    });
                } else {
                    self.maybe_dispatch_diff();
                }
            }
            ChangesAction::SwapSnapshots => {
                if self.change.target_id.is_some() {
                    std::mem::swap(&mut self.change.baseline_id, &mut self.change.target_id);
                    std::mem::swap(
                        &mut self.change.baseline_snapshot,
                        &mut self.change.target_snapshot,
                    );
                    self.change.last_diff_pair = None;
                    self.maybe_dispatch_diff();
                } else {
                    self.push_toast(tr!(select_two_saved_snapshots_to_swap_live_scan), false);
                }
            }
            ChangesAction::LoadIntoDisk(id) => {
                let _ = self.worker.tx.send(WorkerCommand::LoadSnapshot {
                    id,
                    slot: SnapshotSlot::LoadIntoDisk,
                });
            }
            ChangesAction::TogglePin(id) => {
                let _ = self.worker.tx.send(WorkerCommand::TogglePinSnapshot { id });
            }
            ChangesAction::DeleteSnapshot(id) => {
                let _ = self.worker.tx.send(WorkerCommand::DeleteSnapshot { id });
            }
            ChangesAction::RenameSnapshot { id, label } => {
                let _ = self
                    .worker
                    .tx
                    .send(WorkerCommand::RenameSnapshot { id, label });
            }
            ChangesAction::CollectPath { path, bytes } => {
                self.collect_change(host_id, path, bytes);
            }
            ChangesAction::OpenMenu { path, bytes } => {
                self.open_path_popup(host_id, path, bytes);
            }
            ChangesAction::JumpToLensStudio => {
                pane.resource_tab = ResourceTab::Lenses;
            }
        }
    }

    fn render_modals(&mut self, ctx: &egui::Context, theme: &Theme) {
        if self.add_ssh.open {
            let mut open = self.add_ssh.open;
            egui::Window::new(tr!(add_ssh_host))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(tr!(connect_any_reachable_ssh_machine_with_optional_heft));
                    egui::Grid::new("add_ssh_grid")
                        .num_columns(2)
                        .show(ui, |ui| {
                            ui.label(tr!(label));
                            ui.text_edit_singleline(&mut self.add_ssh.label);
                            ui.end_row();
                            ui.label(tr!(ssh_target_host));
                            ui.text_edit_singleline(&mut self.add_ssh.target);
                            ui.end_row();
                            ui.label(tr!(user_optional));
                            ui.text_edit_singleline(&mut self.add_ssh.user);
                            ui.end_row();
                            ui.label(tr!(port_optional));
                            ui.text_edit_singleline(&mut self.add_ssh.port);
                            ui.end_row();
                            ui.label(tr!(default_path));
                            ui.text_edit_singleline(&mut self.add_ssh.default_path);
                            ui.end_row();
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if pill_button(
                            ui,
                            ui.scope_id().with("save_ssh_host_btn"),
                            tr!(add_host),
                            false,
                            PillStyle::Primary,
                            theme,
                        )
                        .clicked()
                        {
                            let target = self.add_ssh.target.trim().to_string();
                            if !target.is_empty() {
                                let label = if self.add_ssh.label.trim().is_empty() {
                                    target.clone()
                                } else {
                                    self.add_ssh.label.trim().to_string()
                                };
                                let id = HostId::ssh(&target);
                                let profile = HostProfile {
                                    id: id.clone(),
                                    label,
                                    kind: HostKind::Ssh {
                                        target,
                                        user: (!self.add_ssh.user.trim().is_empty())
                                            .then(|| self.add_ssh.user.trim().to_string()),
                                        port: self.add_ssh.port.trim().parse().ok(),
                                        identity_file: None,
                                        default_path: if self.add_ssh.default_path.trim().is_empty()
                                        {
                                            "~".into()
                                        } else {
                                            self.add_ssh.default_path.trim().to_string()
                                        },
                                    },
                                    from_ssh_config: false,
                                };
                                let _ = self
                                    .worker
                                    .tx
                                    .send(WorkerCommand::RegisterHost(profile.clone()));
                                if !self.settings.host_visible(&id) {
                                    self.settings.set_host_visible(&id, true);
                                    self.persist_settings();
                                }
                                if !self.hosts_order.contains(&id) {
                                    self.hosts_order.push(id.clone());
                                }
                                self.hosts
                                    .insert(id.clone(), HostRuntimeState::new(profile));
                                let all_profiles: Vec<HostProfile> =
                                    self.hosts.values().map(|h| h.profile.clone()).collect();
                                if let Err(error) = save_custom_hosts(
                                    &self.settings.resolved_hosts_path(),
                                    &all_profiles,
                                ) {
                                    self.push_toast(error.to_string(), true);
                                    return;
                                }
                                self.add_ssh = AddSshModal {
                                    default_path: "~".into(),
                                    ..Default::default()
                                };
                            }
                        }
                        if ui.button(tr!(cancel)).clicked() {
                            self.add_ssh.open = false;
                        }
                    });
                });
            if !open {
                self.add_ssh.open = false;
            }
        }

        if self.save_snap_modal.open {
            let mut open = self.save_snap_modal.open;
            let hid = self.pane.host_id.clone();
            let (has_disk, has_tel) = self.hosts.get(&hid).map_or((false, false), |h| {
                (
                    h.scan.live_disk().is_some(),
                    !h.telemetry_history.is_empty(),
                )
            });
            egui::Window::new(tr!(save_snapshot))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(format!(
                            tr!(capture_state_of_to_compressed_snapshot_storage_fmt),
                            hid = hid
                        ))
                        .size(12.0)
                        .color(theme.text_dim),
                    );
                    ui.add_space(6.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.save_snap_modal.label)
                            .hint_text(tr!(label_optional_e_g_before_cargo_clean))
                            .desired_width(280.0),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add_enabled(
                            has_disk,
                            egui::Checkbox::new(&mut self.save_snap_modal.include_disk, tr!(disk)),
                        );
                        ui.add_enabled(
                            has_tel,
                            egui::Checkbox::new(&mut self.save_snap_modal.include_cpu, tr!(cpu)),
                        );
                        ui.add_enabled(
                            has_tel,
                            egui::Checkbox::new(
                                &mut self.save_snap_modal.include_memory,
                                tr!(memory),
                            ),
                        );
                    });
                    let scope = SnapshotScope::from_parts(
                        self.save_snap_modal.include_disk && has_disk,
                        self.save_snap_modal.include_cpu && has_tel,
                        self.save_snap_modal.include_memory && has_tel,
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(!scope.is_empty(), |ui| {
                            if (pill_button(
                                ui,
                                ui.scope_id().with("modal_save_snap_confirm"),
                                tr!(save_snapshot),
                                false,
                                PillStyle::Primary,
                                theme,
                            )
                            .clicked()
                                || enter)
                                && !scope.is_empty()
                            {
                                let lbl = self.save_snap_modal.label.trim().to_string();
                                self.save_snap_modal.open = false;
                                self.save_snap_modal.label.clear();
                                self.save_active_host_snapshot(lbl, scope);
                            }
                        });
                        if ui.button(tr!(cancel)).clicked() {
                            self.save_snap_modal.open = false;
                        }
                    });
                });
            if !open {
                self.save_snap_modal.open = false;
            }
        }

        if self.new_dim_modal.open {
            let mut open = self.new_dim_modal.open;
            egui::Window::new(tr!(new_dimension))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    egui::Grid::new("new_dim_modal_grid")
                        .num_columns(2)
                        .show(ui, |ui| {
                            ui.label(tr!(dimension_name));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.new_dim_modal.name)
                                    .hint_text(tr!(e_g_owner_retention))
                                    .desired_width(210.0),
                            );
                            ui.end_row();
                            ui.label(tr!(question));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.new_dim_modal.question)
                                    .hint_text(tr!(what_question_does_it_answer))
                                    .desired_width(210.0),
                            );
                            ui.end_row();
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if pill_button(
                            ui,
                            ui.scope_id().with("modal_new_dim_confirm"),
                            tr!(create_dimension),
                            false,
                            PillStyle::Primary,
                            theme,
                        )
                        .clicked()
                        {
                            let name = self.new_dim_modal.name.trim().to_string();
                            if !name.is_empty()
                                && !self.lens_cfg.dimensions.iter().any(|d| d.dimension == name)
                            {
                                self.lens_cfg.dimensions.push(DimensionDef {
                                    dimension: name,
                                    policy: DimensionPolicy {
                                        question: self.new_dim_modal.question.trim().to_string(),
                                        resources: vec![
                                            ResourceKind::Disk,
                                            ResourceKind::Cpu,
                                            ResourceKind::Memory,
                                        ],
                                        manual: false,
                                        highlight_mark: None,
                                    },
                                    marks: std::collections::BTreeMap::new(),
                                    each: Vec::new(),
                                    derive: None,
                                });
                                self.studio.selected_dim_idx = self.lens_cfg.dimensions.len() - 1;
                                self.studio.dirty = true;
                                self.recompile_lenses();
                                if self.settings.auto_save_lens_rules
                                    && self.engine.save(&self.lens_path).is_ok()
                                {
                                    self.studio.dirty = false;
                                }
                                self.new_dim_modal.open = false;
                            }
                        }
                        if ui.button(tr!(cancel)).clicked() {
                            self.new_dim_modal.open = false;
                        }
                    });
                });
            if !open {
                self.new_dim_modal.open = false;
            }
        }

        if self.add_rule_modal.open {
            let mut open = self.add_rule_modal.open;
            let dim_label = self
                .lens_cfg
                .dimensions
                .get(self.add_rule_modal.dimension_idx)
                .map(|d| d.dimension.as_str())
                .unwrap_or(tr!(dimension));
            egui::Window::new(format!(tr!(add_rule_fmt), dim_label = dim_label))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut self.add_rule_modal.is_each,
                            false,
                            tr!(mark_pattern),
                        );
                        ui.selectable_value(
                            &mut self.add_rule_modal.is_each,
                            true,
                            tr!(dynamic_child_each),
                        );
                    });
                    ui.add_space(6.0);
                    egui::Grid::new("add_rule_modal_grid")
                        .num_columns(2)
                        .show(ui, |ui| {
                            if !self.add_rule_modal.is_each {
                                ui.label(tr!(category_mark));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.add_rule_modal.mark)
                                        .hint_text(tr!(e_g_regenerable_work))
                                        .desired_width(220.0),
                                );
                                ui.end_row();
                            }
                            ui.label(tr!(pattern));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.add_rule_modal.pattern)
                                    .hint_text(if self.add_rule_modal.is_each {
                                        tr!(e_g_repos)
                                    } else {
                                        tr!(e_g_path_or_target)
                                    })
                                    .desired_width(220.0),
                            );
                            ui.end_row();
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if pill_button(
                            ui,
                            ui.scope_id().with("modal_add_rule_confirm"),
                            tr!(add_rule),
                            false,
                            PillStyle::Primary,
                            theme,
                        )
                        .clicked()
                        {
                            let pat = self.add_rule_modal.pattern.trim().to_string();
                            let idx = self.add_rule_modal.dimension_idx;
                            if self.add_rule_modal.is_each {
                                if !pat.is_empty()
                                    && let Some(dim) = self.lens_cfg.dimensions.get_mut(idx)
                                {
                                    dim.each.push(pat);
                                    self.studio.dirty = true;
                                    self.recompile_lenses();
                                    if self.settings.auto_save_lens_rules
                                        && self.engine.save(&self.lens_path).is_ok()
                                    {
                                        self.studio.dirty = false;
                                    }
                                    self.add_rule_modal.open = false;
                                }
                            } else {
                                let mark = self.add_rule_modal.mark.trim().to_string();
                                if !mark.is_empty()
                                    && !pat.is_empty()
                                    && let Some(dim_name) = self
                                        .lens_cfg
                                        .dimensions
                                        .get(idx)
                                        .map(|d| d.dimension.clone())
                                {
                                    self.assign_path_to_mark(dim_name, mark, pat);
                                    self.add_rule_modal.open = false;
                                }
                            }
                        }
                        if ui.button(tr!(cancel)).clicked() {
                            self.add_rule_modal.open = false;
                        }
                    });
                });
            if !open {
                self.add_rule_modal.open = false;
            }
        }

        if self.add_excl_modal.open {
            let mut open = self.add_excl_modal.open;
            egui::Window::new(tr!(exclude_folder_or_file_name))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.add_excl_modal.pattern)
                            .hint_text(tr!(e_g_ds_store_node_modules))
                            .desired_width(260.0),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if pill_button(
                            ui,
                            ui.scope_id().with("modal_add_excl_confirm"),
                            tr!(add_exclusion),
                            false,
                            PillStyle::Primary,
                            theme,
                        )
                        .clicked()
                            || enter
                        {
                            let v = self.add_excl_modal.pattern.trim().to_string();
                            if !v.is_empty() && !self.settings.exclude_names.contains(&v) {
                                self.settings.exclude_names.push(v);
                                self.persist_settings();
                            }
                            self.add_excl_modal.open = false;
                        }
                        if ui.button(tr!(cancel)).clicked() {
                            self.add_excl_modal.open = false;
                        }
                    });
                });
            if !open {
                self.add_excl_modal.open = false;
            }
        }

        self.render_action_dialogs(ctx, theme);

        if self.palette.open {
            let mut open = self.palette.open;
            egui::Window::new(tr!(command_palette_cmd_k))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(480.0)
                .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 72.0))
                .show(ctx, |ui| {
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
                        OpenChanges,
                        ApplyView(String),
                        SetTheme(ThemeKind),
                        JumpPath(String),
                        SaveSnapshot,
                    }
                    let mut items: Vec<(String, CmdItem)> = Vec::new();

                    items.push((
                        tr!(snapshot_save_current_scan_cmd_s).to_string(),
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
                    items.push((
                        tr!(view_changes_active_resource).to_string(),
                        CmdItem::OpenChanges,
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
                    if !q.is_empty() {
                        let active_host = self.pane.host_id.clone();
                        if let Some(h) = self.hosts.get(&active_host)
                            && let Some(tree) = h.scan.tree()
                        {
                            for (_, path, bytes, _) in tree.search_paths(&q, 10) {
                                items.push((
                                    format!(tr!(path_fmt), path, format_bytes(bytes)),
                                    CmdItem::JumpPath(path),
                                ));
                            }
                        }
                    }

                    items.retain(|(label, _)| q.is_empty() || label.to_lowercase().contains(&q));
                    items.truncate(14);

                    if ui.input(|i| i.key_pressed(Key::Escape)) {
                        self.palette.open = false;
                    }
                    if !items.is_empty() {
                        if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                            self.palette.selected_idx =
                                (self.palette.selected_idx + 1) % items.len();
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
                        .max_height(280.0)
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

                    if let Some(cmd) = triggered {
                        match cmd {
                            CmdItem::SwitchHost(hid) => {
                                let target_tab = if matches!(
                                    self.pane.resource_tab,
                                    ResourceTab::Disk | ResourceTab::Cpu | ResourceTab::Memory
                                ) {
                                    self.pane.resource_tab
                                } else {
                                    ResourceTab::Disk
                                };
                                self.navigate_host_resource(hid, target_tab);
                            }
                            CmdItem::SwitchTab(rt) => {
                                self.enter_resource_tab(rt);
                                self.maybe_open_saved_disk();
                                if self.pane.is_in_changes() {
                                    self.sync_changes_context();
                                }
                            }
                            CmdItem::OpenCleanup => match self.pane.resource_tab {
                                ResourceTab::Cpu => {
                                    self.pane.cpu_sub_page = TelemetrySubPage::Cleanup;
                                }
                                ResourceTab::Memory => {
                                    self.pane.mem_sub_page = TelemetrySubPage::Cleanup;
                                }
                                _ => {
                                    self.pane.resource_tab = ResourceTab::Disk;
                                    self.pane.disk_sub_page = DiskSubPage::Cleanup;
                                }
                            },
                            CmdItem::OpenChanges => {
                                match self.pane.resource_tab {
                                    ResourceTab::Cpu => {
                                        self.pane.cpu_sub_page = TelemetrySubPage::Changes;
                                    }
                                    ResourceTab::Memory => {
                                        self.pane.mem_sub_page = TelemetrySubPage::Changes;
                                    }
                                    _ => {
                                        self.pane.resource_tab = ResourceTab::Disk;
                                        self.pane.disk_sub_page = DiskSubPage::Changes;
                                    }
                                }
                                self.sync_changes_context();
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
                                self.pane.resource_tab = ResourceTab::Disk;
                                self.pane.disk_sub_page = DiskSubPage::Explore;
                                self.pane.route_mode = RouteMode::Path;
                                let hid = self.pane.host_id.clone();
                                self.rebuild_pane_for_host(&hid);
                                if let Some(ref vtree) = self.pane.virtual_tree
                                    && let Some(vid) = vtree.find_by_address(&path)
                                {
                                    self.pane.navigate_to(vid);
                                }
                            }
                            CmdItem::SaveSnapshot => {
                                self.open_save_snapshot_modal(
                                    self.pane.resource_tab.snapshot_scope(),
                                );
                            }
                        }
                        self.palette.open = false;
                        self.palette.query.clear();
                    }
                });
            if !open {
                self.palette.open = false;
            }
        }
    }
}

impl eframe::App for HeftApp {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        #[cfg(feature = "diagnostics")]
        let _measurement = heft_application::diagnostics::Operation::DesktopUi.start();
        let ctx = &root.ctx().clone();
        self.drain_worker_events();
        if let Some(next_poll) = self.poll_active_hosts_periodically() {
            ctx.request_repaint_after(next_poll);
        }

        let any_busy = self.hosts.values().any(|h| {
            h.scan.running()
                || matches!(h.agent_status, AgentStatus::Installing(_))
                || h.dupe_scanning
        });
        if any_busy {
            ctx.request_repaint_after(Duration::from_millis(120));
        }

        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
            self.palette.open = !self.palette.open;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Backslash)) {
            if self.pane.is_in_changes() {
                self.change.toggle_split();
            } else if self.pane.resource_tab == ResourceTab::Disk {
                self.pane.toggle_disk_split();
            } else if matches!(
                self.pane.resource_tab,
                ResourceTab::Cpu | ResourceTab::Memory
            ) {
                self.pane.toggle_telemetry_split();
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::I)) {
            self.show_inspector = !self.show_inspector;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.open_save_snapshot_modal(self.pane.resource_tab.snapshot_scope());
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.pane.resource_tab = ResourceTab::Settings;
        }

        self.poll_files(ctx);
        if !self.modal_open() && !ctx.egui_wants_keyboard_input() {
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
                self.undo_last();
            }
            let mut switched_mode_host: Option<HostId> = None;
            let mut enter_changes = false;
            let mut switched_tab: Option<ResourceTab> = None;
            let browsing = self.files_visible();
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
                    switched_tab = Some(ResourceTab::Lenses);
                } else if i.key_pressed(Key::Num6) {
                    switched_tab = Some(ResourceTab::Settings);
                } else if i.key_pressed(Key::V)
                    && self.pane.resource_tab == ResourceTab::Disk
                    && self.pane.disk_sub_page == DiskSubPage::Explore
                {
                    self.pane.disk_view_mode = self.pane.disk_view_mode.next();
                } else if i.key_pressed(Key::M)
                    && matches!(
                        self.pane.resource_tab,
                        ResourceTab::Disk | ResourceTab::Cpu | ResourceTab::Memory
                    )
                    && !self.pane.is_in_changes()
                    && !browsing
                {
                    self.pane.route_mode = match self.pane.route_mode {
                        RouteMode::Path => RouteMode::Lens(self.pane.resource_tab.default_route()),
                        RouteMode::Lens(_) => RouteMode::Path,
                    };
                    self.pane.reset_route_focus();
                    self.pane.show_route();
                    switched_mode_host = Some(self.pane.host_id.clone());
                } else if browsing && i.key_pressed(Key::OpenBracket) {
                    self.files.go_back();
                } else if browsing && i.key_pressed(Key::CloseBracket) {
                    self.files.go_forward();
                } else if browsing {
                } else if i.key_pressed(Key::OpenBracket) {
                    self.pane.go_back();
                } else if i.key_pressed(Key::CloseBracket) {
                    self.pane.go_forward();
                } else if i.key_pressed(Key::Slash) {
                    self.pane.focus_search_requested = true;
                }
            });
            if let Some(tab) = switched_tab {
                self.enter_resource_tab(tab);
                self.maybe_open_saved_disk();
                enter_changes = self.pane.is_in_changes();
            }
            if let Some(hid) = switched_mode_host {
                self.rebuild_pane_for_host(&hid);
            }
            if enter_changes {
                self.sync_changes_context();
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

        egui::Panel::left("heft_left_rail")
            .resizable(false)
            .exact_size(218.0)
            .frame(
                egui::Frame::new()
                    .fill(with_alpha(theme.surface, 0.78))
                    .stroke(Stroke::new(1.0_f32, with_alpha(theme.stroke, 0.7)))
                    .inner_margin(egui::Margin::same(10)),
            )
            .show(root, |ui| {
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
                                        tr!(settings_cmd),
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
                                                tr!(command_palette_cmd_k),
                                                &theme,
                                            )
                                            .clicked()
                                            {
                                                self.palette.open = true;
                                            }
                                            if icon_button(
                                                ui,
                                                ui.scope_id().with("rail_util_inspector"),
                                                IconKind::Inspector,
                                                26.0,
                                                self.show_inspector,
                                                tr!(toggle_inspector_cmd_i),
                                                &theme,
                                            )
                                            .clicked()
                                            {
                                                self.show_inspector = !self.show_inspector;
                                            }
                                            if icon_button(
                                                ui,
                                                ui.scope_id().with("rail_util_snap"),
                                                IconKind::Snapshot,
                                                26.0,
                                                false,
                                                tr!(save_snapshot_cmd_s),
                                                &theme,
                                            )
                                            .clicked()
                                            {
                                                self.open_save_snapshot_modal(
                                                    self.pane.resource_tab.snapshot_scope(),
                                                );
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
                            ui.scope_id().with("rail_overview"),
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
                            ui.scope_id().with("rail_lenses"),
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
                                self.settings_section = SettingsSection::Hosts;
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

                                    let row_w = ui.available_width().max(120.0);
                                    let (hdr_rect, hdr_resp) = ui.allocate_exact_size(
                                        Vec2::new(row_w, 26.0),
                                        Sense::click(),
                                    );
                                    if hdr_resp.hovered() {
                                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                        ui.painter().rect_filled(
                                            hdr_rect,
                                            cr(6.0),
                                            with_alpha(theme.surface_hi, 0.55),
                                        );
                                    }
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
                                    ui.painter().text(
                                        egui::Pos2::new(
                                            host_icon_rect.right() + 6.0,
                                            hdr_rect.center().y,
                                        ),
                                        Align2::LEFT_CENTER,
                                        &host.profile.label,
                                        egui::FontId::proportional(12.5),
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
                                            AgentStatus::Fallback(_) => Some(theme.warn),
                                            AgentStatus::Unknown => None,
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
                                                let path = if is_active_host {
                                                    self.pane.scan_path_input.as_str()
                                                } else {
                                                    self.host_scan_paths
                                                        .get(hid)
                                                        .map_or("/", String::as_str)
                                                };
                                                s.volume_for_path(path)
                                            }) {
                                            let pct = vol.used_pct();
                                            let col = if pct >= 95.0 {
                                                theme.danger
                                            } else if pct >= 85.0 {
                                                theme.warn
                                            } else {
                                                theme.text_dim
                                            };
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

                                        for (rt, icon, metric_lbl, metric_col) in [
                                            (ResourceTab::Disk, IconKind::Disk, disk_str, disk_col),
                                            (ResourceTab::Cpu, IconKind::Cpu, cpu_str, cpu_col),
                                            (
                                                ResourceTab::Memory,
                                                IconKind::Memory,
                                                mem_str,
                                                mem_col,
                                            ),
                                        ] {
                                            if sidebar_nav_row(
                                                ui,
                                                ui.scope_id().with(("host_res", hid, rt.label())),
                                                heft_ui::NavItem {
                                                    kind: icon,
                                                    label: rt.label(),
                                                    trailing: Some((&metric_lbl, metric_col)),
                                                    active: is_active_host && cur_rt == rt,
                                                    indent: 14.0,
                                                },
                                                &theme,
                                            )
                                            .clicked()
                                            {
                                                nav_req = Some((hid.clone(), rt));
                                            }
                                        }
                                        ui.add_space(4.0);
                                    }
                                }
                            });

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
                                tr!(staged_fmt),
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
                                    if ui
                                        .small_button(format!(
                                            "{name} ({}) ×",
                                            actions::total_size(std::slice::from_ref(item))
                                        ))
                                        .on_hover_text(&item.path)
                                        .clicked()
                                    {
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

        if self.show_inspector {
            let host_id = self.pane.host_id.clone();
            let mut pending_collect: Option<(String, u64)> = None;
            let mut pending_rule: Option<(String, String, String)> = None;
            egui::Panel::right("heft_inspector_panel")
                .resizable(true)
                .default_size(275.0)
                .min_size(220.0)
                .frame(
                    egui::Frame::new()
                        .fill(with_alpha(theme.surface, 0.5))
                        .inner_margin(egui::Margin::same(8)),
                )
                .show(root, |ui| {
                    if let Some(host) = self.hosts.get(&host_id) {
                        let selected = if self.files_visible() {
                            let files = &self.files;
                            files.cursor.as_deref().or(Some(files.folder.as_str()))
                        } else {
                            None
                        };
                        match render_inspector(
                            ui,
                            &self.pane,
                            host,
                            &self.change,
                            crate::views::inspector::LensFocus {
                                engine: &self.engine,
                                path: selected,
                            },
                            &theme,
                        ) {
                            InspectorAction::None => {}
                            InspectorAction::CollectPath { path, bytes } => {
                                pending_collect = Some((path, bytes));
                            }
                            InspectorAction::QuickAddRule {
                                dimension,
                                mark,
                                pattern,
                            } => {
                                pending_rule = Some((dimension, mark, pattern));
                            }
                        }
                    }
                });
            if let Some((path, bytes)) = pending_collect {
                if self.pane.is_in_changes() {
                    self.collect_change(&host_id, path, bytes);
                } else {
                    self.add_to_collector(&host_id, path, bytes);
                }
            }
            if let Some((dimension, mark, pattern)) = pending_rule
                && let Some(dim) = self
                    .lens_cfg
                    .dimensions
                    .iter_mut()
                    .find(|d| d.dimension == dimension)
            {
                dim.marks.entry(mark.clone()).or_default().push(pattern);
                self.studio.dirty = true;
                self.recompile_lenses();
                self.push_toast(
                    format!(tr!(added_rule_fmt), dimension = dimension, mark = mark),
                    false,
                );
            }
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
        self.render_modals(ctx, &theme);
        paint_lens_drag_ghost(ctx, &theme);

        let mut undo_clicked = false;
        if !self.toasts.is_empty() {
            egui::Area::new(egui::Id::unique("heft_toasts"))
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
                                    if toast.can_undo && ui.button(tr!(undo)).clicked() {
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

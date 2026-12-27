use heft_core::HostId;
mod actions;
mod snapshots;
use crate::settings::{AppSettings, default_settings_path, load_settings, save_settings};
use crate::state::{
    AddExclusionModal, AddRuleModal, AddSshModal, ChangeModeState, CollectorItem,
    CommandPaletteState, ConfirmDeleteModal, ConfirmKillModal, DiskSubPage, HostRuntimeState,
    LensStudioState, NewDimensionModal, PaneState, ResourceTab, RouteMode, SaveSnapshotModal,
    SettingsSection, TelemetrySubPage, ToastMessage, paint_lens_drag_ghost, rebuild_pane_disk_tree,
    rebuild_pane_process_tree,
};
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
use heft_application::{WorkerCommand, WorkerEvent, WorkerHandle, spawn_worker};
use heft_core::action::RemovalMode;
use heft_core::format::format_bytes;

use heft_core::snapshot::{ChangeResource, SnapshotScope};
use heft_lenses::{
    DimensionDef, DimensionPolicy, LensConfig, LensEngine, LensViewDef, ProcessMetric,
    ResourceKind, starter_config,
};
use heft_remote::{AgentOperation, AgentStatus};
use heft_remote::{
    HostKind, HostProfile, discover_ssh_routes, load_saved_hosts, save_custom_hosts,
};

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
    snapshot_usage: Option<heft_scanner::SnapshotUsage>,
    lens_path: PathBuf,
    lens_cfg: LensConfig,
    engine: LensEngine,
    hosts_order: Vec<HostId>,
    hosts: HashMap<HostId, HostRuntimeState>,
    expanded_hosts: HashSet<HostId>,
    host_scan_paths: HashMap<HostId, String>,
    pane: PaneState,
    collector: Vec<CollectorItem>,
    show_inspector: bool,
    worker: WorkerHandle<AuthorizedAction>,
    last_telemetry_poll: Instant,
    last_remote_poll: Instant,
    toasts: Vec<ToastMessage>,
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
    snapshots: snapshots::Snapshots,
}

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

        let profiles = load_saved_hosts(&settings.resolved_hosts_path());
        let ctx = cc.egui_ctx.clone();
        let worker = spawn_worker(
            profiles.clone(),
            settings.resolved_snapshots_dir(),
            move || ctx.request_repaint(),
        );

        let mut hosts_order = Vec::new();
        let mut hosts = HashMap::new();
        let mut host_scan_paths = HashMap::new();
        for p in profiles {
            hosts_order.push(p.id.clone());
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
        if let Some(p) = initial_path {
            let s = p.to_string_lossy().into_owned();
            pane.scan_path_input = s.clone();
            pane.resource_tab = ResourceTab::Disk;
            host_scan_paths.insert(HostId::LOCAL, s);
        }

        configure_fonts(&cc.egui_ctx);
        let theme = theme_for(settings.theme);
        apply_theme(&cc.egui_ctx, &theme);

        let _ = worker.tx.send(WorkerCommand::PollTelemetry {
            host_id: HostId::LOCAL,
        });
        let _ = worker.tx.send(WorkerCommand::ListSnapshots);

        let mut expanded_hosts = HashSet::new();
        expanded_hosts.insert(HostId::LOCAL);

        let show_inspector = settings.show_inspector_on_startup;
        let now = Instant::now();
        let mut app = Self {
            settings_path,
            settings,
            settings_section: SettingsSection::General,
            snapshot_usage: None,
            lens_path,
            lens_cfg,
            engine,
            hosts_order,
            hosts,
            expanded_hosts,
            host_scan_paths,
            pane,
            collector: Vec::new(),
            show_inspector,
            worker,
            last_telemetry_poll: now,
            last_remote_poll: now,
            toasts: Vec::new(),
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
            snapshots: snapshots::Snapshots::new(cc.egui_ctx.clone()),
        };

        if app.pane.resource_tab == ResourceTab::Disk {
            let p = app.pane.scan_path_input.clone();
            app.start_scan(&HostId::LOCAL, &p);
        }

        app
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
            self.pane.scrubbed_sample_idx = None;
            self.pane.selected_pid = None;
            self.expanded_hosts.insert(hid.clone());
            self.rebuild_pane_for_host(&hid);
        }

        self.pane.resource_tab = tab;
        if self.pane.is_in_changes() {
            self.sync_changes_context();
        }
    }

    fn sync_changes_context(&mut self) {
        self.change.live_host_id = self.pane.host_id.clone();
    }

    fn open_save_snapshot_modal(&mut self, scope: SnapshotScope) {
        if self.snapshots.inspecting() {
            return;
        }
        self.prepare_snapshot(&self.pane.host_id.clone(), scope);
    }

    fn prepare_snapshot(&mut self, host_id: &HostId, scope: SnapshotScope) {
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
        let list = dim.marks.entry(mark.clone()).or_default();
        if !list.contains(&pattern) {
            list.push(pattern.clone());
        }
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
        let ticket = host.scan.start();
        host.last_error = None;
        if self
            .worker
            .tx
            .send(WorkerCommand::StartDiskScan {
                host_id: host_id.clone(),
                path: path.to_string(),
                options: self.settings.to_scan_options(),
                lens_cfg: self.lens_cfg.clone(),
                ticket,
            })
            .is_err()
        {
            host.scan.cancel();
        }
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

    fn reload_snapshot_folder(&mut self) {
        self.snapshot_usage = None;
        self.snapshots.refresh();
        self.change.snapshots.clear();
        self.change.history = Default::default();
        self.change.baseline_id = None;
        self.change.target_id = None;
        self.change.clear_result();
        let _ = self.worker.tx.send(WorkerCommand::SetSnapshotsDir(
            self.settings.resolved_snapshots_dir(),
        ));
        let _ = self.worker.tx.send(WorkerCommand::ListSnapshots);
    }

    fn save_active_host_snapshot(&mut self, label: String, scope: SnapshotScope) {
        if self
            .snapshot_usage
            .as_ref()
            .is_none_or(|u| u.directory != self.settings.resolved_snapshots_dir())
        {
            self.push_toast(tr!(apply_snapshot_folder), true);
            return;
        }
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
            budget: self.settings.snapshot_budget,
        });
    }

    fn recompile_lenses(&mut self) {
        match LensEngine::new(self.lens_cfg.clone()) {
            Ok(engine) => {
                self.engine = engine;
                let ids = self.hosts_order.clone();
                for id in ids {
                    self.rebuild_pane_for_host(&id);
                    if let Some(tree) = self.hosts.get(&id).and_then(|h| h.scan.tree().cloned()) {
                        let _ = self.worker.tx.send(WorkerCommand::RecomputeAudit {
                            host_id: id,
                            tree,
                            lens_cfg: self.lens_cfg.clone(),
                        });
                    }
                }
                self.snapshots.refresh();
            }
            Err(err) => {
                self.push_toast(format!(tr!(lens_rule_error_fmt), err = err), true);
            }
        }
    }

    fn ensure_remote_agent_if_needed(&mut self, host_id: &HostId) {
        let op = if self.settings.auto_provision_remote_agent {
            AgentOperation::Install
        } else {
            AgentOperation::Check
        };
        self.manage_agent(host_id, op);
    }

    fn manage_agent(&mut self, host_id: &HostId, operation: AgentOperation) {
        if let Some(h) = self.hosts.get_mut(host_id)
            && h.profile.is_remote()
            && !matches!(h.agent_status, AgentStatus::Installing(_))
        {
            h.agent_status = AgentStatus::Installing(tr!(checking_remote_host).into());
            let _ = self.worker.tx.send(WorkerCommand::EnsureAgent {
                host_id: host_id.clone(),
                operation,
            });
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
                        AgentStatus::Missing => Some(format!("{host_id}: {}", tr!(agent_missing))),
                        AgentStatus::Outdated(v) => {
                            Some(format!(tr!(agent_update_fmt), v, env!("CARGO_PKG_VERSION")))
                        }
                        _ => None,
                    };
                    let is_err = matches!(status, AgentStatus::Fallback(_));
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.agent_status = status;
                    }
                    if let Some(text) = msg {
                        self.push_toast(text, is_err);
                    }
                }
                WorkerEvent::RemoteScanProgress {
                    ticket,
                    host_id,
                    files,
                    bytes,
                    current_path,
                } => {
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.scan.report(&ticket, files, bytes, current_path);
                    }
                }
                WorkerEvent::DiskScanPartial { ticket, host_id } => {
                    if let Some(h) = self.hosts.get_mut(&host_id)
                        && let Some(tree) = ticket.take_preview()
                        && h.preview(&ticket, tree)
                    {
                        self.rebuild_pane_for_host(&host_id);
                    }
                }
                WorkerEvent::DirectoryEstimate {
                    ticket,
                    host_id,
                    tree,
                } => {
                    if let Some(h) = self.hosts.get_mut(&host_id)
                        && h.scan.finish_estimate(&ticket, tree)
                    {
                        h.cleanables.clear();
                        h.audit = None;
                        h.disk_revision = h.disk_revision.wrapping_add(1);
                        self.rebuild_pane_for_host(&host_id);
                    }
                }
                WorkerEvent::DiskScanComplete {
                    ticket,
                    host_id,
                    tree,
                    cleanables,
                    audit,
                } => {
                    let Some(h) = self.hosts.get_mut(&host_id) else {
                        continue;
                    };
                    if !h.scan.complete(&ticket, tree) {
                        continue;
                    }

                    h.disk_revision = h.disk_revision.wrapping_add(1);

                    h.cleanables = cleanables;
                    h.audit = audit;
                    self.rebuild_pane_for_host(&host_id);
                    self.push_toast(format!(tr!(scan_complete_on_fmt), host_id = host_id), false);
                }
                WorkerEvent::DiskScanError {
                    ticket,
                    host_id,
                    message,
                } => {
                    let Some(h) = self.hosts.get_mut(&host_id) else {
                        continue;
                    };
                    if !h.scan.fail(&ticket) {
                        continue;
                    }

                    h.last_error = Some(message.clone());
                    self.push_toast(
                        format!(tr!(scan_error_fmt), host_id = host_id, message = message),
                        true,
                    );
                }
                WorkerEvent::TelemetryUpdate {
                    host_id,
                    snapshot,
                    used_agent,
                } => {
                    if self.hosts.get(&host_id).is_some_and(|h| {
                        h.profile.is_remote() && matches!(h.agent_status, AgentStatus::Unknown)
                    }) {
                        self.manage_agent(&host_id, AgentOperation::Check);
                    }
                    let procs = snapshot.processes.clone();
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.telemetry_history.push(snapshot);
                        h.telemetry_revision = h.telemetry_revision.wrapping_add(1);
                        h.telemetry_used_agent = used_agent;
                        h.last_error = None;
                    }
                    if self.pane.host_id == host_id
                        && matches!(
                            self.pane.resource_tab,
                            ResourceTab::Cpu | ResourceTab::Memory
                        )
                        && self.pane.scrubbed_sample_idx.is_none()
                    {
                        let metric = if self.pane.resource_tab == ResourceTab::Memory {
                            ProcessMetric::Memory
                        } else {
                            ProcessMetric::Cpu
                        };
                        rebuild_pane_process_tree(&mut self.pane, &procs, &self.engine, metric);
                    }
                }
                WorkerEvent::TelemetryError { host_id, message } => {
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.last_error = Some(message.clone());
                    }
                }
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
                WorkerEvent::AuditReady {
                    host_id,
                    tree,
                    audit,
                } => {
                    if let Some(h) = self.hosts.get_mut(&host_id)
                        && h.scan
                            .tree()
                            .is_some_and(|current| Arc::ptr_eq(current, &tree))
                    {
                        h.audit = Some(audit);
                    }
                }
                WorkerEvent::SnapshotsListed(list, usage) => {
                    if usage.directory != self.settings.resolved_snapshots_dir() {
                        continue;
                    }
                    self.snapshot_usage = Some(usage);
                    self.change.snapshots = list;
                    let exists = |id: &String| self.change.snapshots.iter().any(|m| &m.id == id);
                    if self
                        .change
                        .baseline_id
                        .as_ref()
                        .is_some_and(|id| !exists(id))
                        || self.change.target_id.as_ref().is_some_and(|id| !exists(id))
                    {
                        self.change.baseline_id = None;
                        self.change.target_id = None;
                        self.change.clear_result();
                    }
                }
                WorkerEvent::SnapshotLimitReached(bytes) => {
                    self.change.is_saving_snapshot = false;
                    self.push_toast(format!(tr!(budget_exceeded), format_bytes(bytes)), true);
                }
                WorkerEvent::SnapshotSaved(meta, removed) => {
                    if removed > 0 {
                        self.push_toast(format!(tr!(budget_removed), removed), false);
                    }
                    self.change.is_saving_snapshot = false;
                    self.push_toast(format!(tr!(saved_snapshot_fmt), meta.label), false);
                }
                WorkerEvent::SnapshotDeleted(id) => {
                    self.push_toast(format!(tr!(deleted_snapshot_fmt), id = id), false);
                }
                WorkerEvent::SnapshotError(msg) => {
                    self.change.is_saving_snapshot = false;
                    self.push_toast(format!(tr!(snapshot_error_fmt), msg = msg), true);
                }
            }
        }
    }

    fn poll_active_hosts_periodically(&mut self) {
        let now = Instant::now();
        let local_interval = Duration::from_millis(self.settings.local_poll_interval_ms.max(500));
        if now.duration_since(self.last_telemetry_poll) >= local_interval {
            self.last_telemetry_poll = now;
            let _ = self.worker.tx.send(WorkerCommand::PollTelemetry {
                host_id: HostId::LOCAL,
            });
        }

        let remote_interval =
            Duration::from_millis(self.settings.remote_poll_interval_ms.max(1000));
        if now.duration_since(self.last_remote_poll) >= remote_interval {
            self.last_remote_poll = now;
            self.refresh_connected_hosts(false);
        }
    }

    fn refresh_connected_hosts(&self, include_local: bool) {
        for host in self.hosts.values() {
            let poll = if host.profile.is_remote() {
                !host.telemetry_history.is_empty() && host.last_error.is_none()
            } else {
                include_local
            };
            if poll {
                let _ = self.worker.tx.send(WorkerCommand::PollTelemetry {
                    host_id: host.profile.id.clone(),
                });
            }
        }
    }

    fn open_ssh_picker(&mut self) {
        self.add_ssh.routes = if self.settings.auto_discover_ssh_config {
            discover_ssh_routes()
                .into_iter()
                .map(|route| route.target().to_owned())
                .collect()
        } else {
            Vec::new()
        };
        self.add_ssh.open = true;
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
        if self.show_inspection(ui, theme) {
            return;
        }
        let border = Stroke::new(1.0_f32, with_alpha(theme.stroke, 0.45));

        egui::Frame::new()
            .fill(with_alpha(theme.surface, 0.55))
            .stroke(border)
            .corner_radius(cr(10.0))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                let mut pane = std::mem::replace(&mut self.pane, PaneState::placeholder());

                match pane.resource_tab {
                    ResourceTab::Overview => {
                        match render_overview(
                            ui,
                            &self.hosts_order,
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
                            OverviewAction::ManageAgent(id, op) => self.manage_agent(&id, op),
                            OverviewAction::PollHost(target_hid) => {
                                self.ensure_remote_agent_if_needed(&target_hid);
                                let _ = self.worker.tx.send(WorkerCommand::PollTelemetry {
                                    host_id: target_hid,
                                });
                            }
                            OverviewAction::RefreshAllHosts => {
                                self.refresh_connected_hosts(true);
                                let _ = self.worker.tx.send(WorkerCommand::ListSnapshots);
                            }
                            OverviewAction::OpenAddSshModal => {
                                self.open_ssh_picker();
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
                        let clean_count =
                            self.hosts.get(&host_id).map_or(0, |h| h.cleanables.len());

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
                                (
                                    DiskSubPage::Explore,
                                    IconKind::Disk,
                                    tr!(explore).to_string(),
                                ),
                                (DiskSubPage::Cleanup, IconKind::Cleanup, cleanup_lbl),
                                (
                                    DiskSubPage::Changes,
                                    IconKind::Diff,
                                    tr!(compare).to_string(),
                                ),
                            ] {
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
                                        ui.ctx().request_repaint();
                                    }
                                }
                            }
                        });
                        ui.add_space(6.0);

                        match pane.disk_sub_page {
                            DiskSubPage::Explore => {
                                if self.hosts.contains_key(&host_id) {
                                    self.render_route_bar_for_pane(ui, &mut pane, theme);
                                    ui.add_space(6.0);
                                    let snap_act = render_snapshot_strip(
                                        ui,
                                        &self.change.snapshots,
                                        &host_id,
                                        ChangeResource::Disk,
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
                                            for (p, b) in items {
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
                                (TelemetrySubPage::Changes, IconKind::Diff, tr!(compare)),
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
                                        ui.ctx().request_repaint();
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
                                        change_res,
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
                                    if let Some(tree) = host.scan.tree() {
                                        let _ =
                                            self.worker.tx.send(WorkerCommand::RecomputeAudit {
                                                host_id: host_id.clone(),
                                                tree: tree.clone(),
                                                lens_cfg: self.lens_cfg.clone(),
                                            });
                                    }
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
                            self.snapshot_usage.as_ref(),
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
                            SettingsAction::ManageSnapshots => {
                                pane.resource_tab = ResourceTab::Disk;
                                pane.disk_sub_page = DiskSubPage::Changes;
                                self.change.show_manager = true;
                                self.change.history = Default::default();
                                self.change.baseline_id = None;
                                self.change.target_id = None;
                                self.change.live_host_id = pane.host_id.clone();
                                let _ = self.worker.tx.send(WorkerCommand::ListSnapshots);
                            }
                            SettingsAction::RefreshUsage => {
                                let _ = self.worker.tx.send(WorkerCommand::ListSnapshots);
                            }
                            SettingsAction::ReloadStoragePaths => {
                                self.persist_settings();
                                self.reload_snapshot_folder();

                                let new_lens_path = self.settings.resolved_lenses_path();
                                let home = self.lens_cfg.home.clone();
                                if let Ok(eng) = LensEngine::load_or_default(&new_lens_path, &home)
                                {
                                    self.lens_path = new_lens_path;
                                    self.lens_cfg = eng.config().clone();
                                    self.engine = eng;
                                    self.recompile_lenses();
                                }
                                self.push_toast(tr!(reloaded_storage_paths_snapshots), false);
                            }
                            SettingsAction::OpenAddSshModal => {
                                self.open_ssh_picker();
                            }
                            SettingsAction::OpenAddExclusionModal => {
                                self.add_excl_modal = AddExclusionModal {
                                    open: true,
                                    pattern: String::new(),
                                };
                            }
                            SettingsAction::RemoveCustomHost(rm_id) => {
                                self.hosts.remove(&rm_id);
                                self.hosts_order.retain(|id| id != &rm_id);
                                self.expanded_hosts.remove(&rm_id);
                                let _ = self
                                    .worker
                                    .tx
                                    .send(WorkerCommand::UnregisterHost(rm_id.clone()));
                                if pane.host_id == rm_id {
                                    pane.host_id = HostId::LOCAL;
                                }
                                let all_profiles: Vec<HostProfile> =
                                    self.hosts.values().map(|h| h.profile.clone()).collect();
                                if let Err(error) = save_custom_hosts(
                                    &self.settings.resolved_hosts_path(),
                                    &all_profiles,
                                ) {
                                    self.push_toast(error.to_string(), true);
                                    return;
                                }
                                self.push_toast(
                                    format!(tr!(removed_host_fmt), rm_id = rm_id),
                                    false,
                                );
                            }
                            SettingsAction::ManageAgent(id, op) => self.manage_agent(&id, op),
                            SettingsAction::RediscoverHosts => {
                                self.persist_settings();
                                let loaded = load_saved_hosts(&self.settings.resolved_hosts_path());
                                let mut new_order = Vec::new();
                                let mut new_map = HashMap::new();
                                for p in loaded {
                                    let _ =
                                        self.worker.tx.send(WorkerCommand::RegisterHost(p.clone()));
                                    new_order.push(p.id.clone());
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
                                self.settings = AppSettings::default();
                                self.reload_snapshot_folder();
                                let t = theme_for(self.settings.theme);
                                apply_theme(ui.ctx(), &t);
                                self.persist_settings();
                                self.push_toast(tr!(settings_reset_to_defaults), false);
                            }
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
        let latest_procs = host.telemetry_history.latest().map(|s| s.processes.clone());
        match rb_act {
            RouteBarAction::None => {}
            RouteBarAction::RouteChanged => {
                if let Some(tree) = disk_tree {
                    rebuild_pane_disk_tree(pane, &tree, &self.engine);
                }
                if let Some(procs) = latest_procs {
                    let metric = if pane.resource_tab == ResourceTab::Memory {
                        ProcessMetric::Memory
                    } else {
                        ProcessMetric::Cpu
                    };
                    rebuild_pane_process_tree(pane, &procs, &self.engine, metric);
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
                    if let Some(tree) = disk_tree {
                        rebuild_pane_disk_tree(pane, &tree, &self.engine);
                    }
                    if let Some(procs) = latest_procs {
                        let metric = if pane.resource_tab == ResourceTab::Memory {
                            ProcessMetric::Memory
                        } else {
                            ProcessMetric::Cpu
                        };
                        rebuild_pane_process_tree(pane, &procs, &self.engine, metric);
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
            SnapshotStripAction::OpenSaveModal(scope) => self.prepare_snapshot(host_id, scope),
            SnapshotStripAction::Open {
                snapshot_id,
                resource,
            } => self.open_snapshot(pane, snapshot_id, resource),
            SnapshotStripAction::History(resource) => {
                self.change.history = crate::state::SnapshotHistory {
                    host: Some(host_id.clone()),
                    resource: Some(resource),
                    ..Default::default()
                };
                self.change.show_manager = true;
                self.change.live_host_id = host_id.clone();
                enter_changes(pane, resource);
                let _ = self.worker.tx.send(WorkerCommand::ListSnapshots);
            }
            SnapshotStripAction::OpenChanges(resource) => {
                self.change.show_manager = false;
                self.change.live_host_id = host_id.clone();
                enter_changes(pane, resource);
            }
        }
    }

    fn focus_snapshot_host(&mut self, pane: &mut PaneState, id: &str) {
        let Some(meta) = self.change.snapshots.iter().find(|m| m.id == id) else {
            return;
        };
        if meta.host_id != pane.host_id && self.hosts.contains_key(&meta.host_id) {
            let host = meta.host_id.clone();
            std::mem::swap(&mut self.pane, pane);
            self.navigate_host_resource(host, self.pane.resource_tab);
            std::mem::swap(&mut self.pane, pane);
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
                self.snapshots.refresh();
                let _ = self.worker.tx.send(WorkerCommand::ListSnapshots);
            }
            ChangesAction::OpenSaveModal(scope) => self.prepare_snapshot(host_id, scope),
            ChangesAction::SelectBaseline(opt) => {
                self.change.baseline_id = opt;
                self.snapshots.refresh();
            }
            ChangesAction::SelectTarget(opt) => {
                self.change.target_id = opt;
                self.snapshots.refresh();
            }
            ChangesAction::SwapSnapshots => {
                if self.change.target_id.is_some() && self.change.baseline_id.is_some() {
                    std::mem::swap(&mut self.change.baseline_id, &mut self.change.target_id);
                } else {
                    self.push_toast(tr!(select_two_saved_snapshots_to_swap_live_scan), false);
                }
            }
            ChangesAction::Open(id, resource) => {
                self.focus_snapshot_host(pane, &id);
                self.open_snapshot(pane, id, resource);
            }
            ChangesAction::CompareSaved {
                before,
                after,
                resource,
            } => {
                self.focus_snapshot_host(pane, &before);
                self.change.show_manager = false;
                self.change.history.first = None;
                self.change.baseline_id = Some(before);
                self.change.target_id = Some(after);
                self.change.live_host_id = pane.host_id.clone();
                self.snapshots.refresh();
                self.change.clear_result();
                match resource {
                    ChangeResource::Disk => {
                        pane.resource_tab = ResourceTab::Disk;
                        pane.disk_sub_page = DiskSubPage::Changes;
                    }
                    ChangeResource::Cpu => {
                        pane.resource_tab = ResourceTab::Cpu;
                        pane.cpu_sub_page = TelemetrySubPage::Changes;
                    }
                    ChangeResource::Memory => {
                        pane.resource_tab = ResourceTab::Memory;
                        pane.mem_sub_page = TelemetrySubPage::Changes;
                    }
                }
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
                    if !self.add_ssh.routes.is_empty() {
                        egui::ComboBox::from_id_salt("ssh_routes")
                            .selected_text(tr!(choose_ssh_route))
                            .show_ui(ui, |ui| {
                                for route in &self.add_ssh.routes {
                                    if ui.selectable_label(self.add_ssh.target == *route, route).clicked() {
                                        self.add_ssh.target.clone_from(route);
                                    }
                                }
                            });
                    }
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
                            if !target.is_empty() && !target.starts_with('-') {
                                let label = if self.add_ssh.label.trim().is_empty() {
                                    target.clone()
                                } else {
                                    self.add_ssh.label.trim().to_string()
                                };
                                let id = HostId::ssh(&target);
                                if self.hosts.contains_key(&id) || self.hosts.values().any(|host| matches!(&host.profile.kind, HostKind::Ssh {target: saved, ..} if saved == &target)) {
                                    self.push_toast(tr!(ssh_route_exists), true);
                                    return;
                                }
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
                                let mut profiles: Vec<_> = self.hosts.values().map(|h| h.profile.clone()).collect();
                                profiles.push(profile.clone());
                                if let Err(error) = save_custom_hosts(&self.settings.resolved_hosts_path(), &profiles) {
                                    self.push_toast(error.to_string(), true);
                                    return;
                                }
                                let _ = self.worker.tx.send(WorkerCommand::RegisterHost(profile.clone()));
                                self.hosts_order.push(id.clone());
                                self.hosts.insert(id, HostRuntimeState::new(profile));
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
                                self.pane.resource_tab = rt;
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
                                self.open_save_snapshot_modal(SnapshotScope::all());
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
        self.poll_active_hosts_periodically();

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
            self.open_save_snapshot_modal(SnapshotScope::all());
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Comma)) {
            self.pane.resource_tab = ResourceTab::Settings;
        }

        let modal_open = self.palette.open
            || self.add_ssh.open
            || self.save_snap_modal.open
            || self.new_dim_modal.open
            || self.add_rule_modal.open
            || self.add_excl_modal.open
            || self.confirm_delete.is_some()
            || self.confirm_kill.is_some();
        if !modal_open && !ctx.egui_wants_keyboard_input() {
            let mut switched_mode_host: Option<HostId> = None;
            let previous_tab = self.pane.resource_tab;
            ctx.input(|i| {
                if i.key_pressed(Key::Num1) {
                    self.pane.resource_tab = ResourceTab::Overview;
                } else if i.key_pressed(Key::Num2) {
                    self.pane.resource_tab = ResourceTab::Disk;
                } else if i.key_pressed(Key::Num3) {
                    self.pane.resource_tab = ResourceTab::Cpu;
                } else if i.key_pressed(Key::Num4) {
                    self.pane.resource_tab = ResourceTab::Memory;
                } else if i.key_pressed(Key::Num5) {
                    self.pane.resource_tab = ResourceTab::Lenses;
                } else if i.key_pressed(Key::Num6) {
                    self.pane.resource_tab = ResourceTab::Settings;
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
                {
                    self.pane.route_mode = match self.pane.route_mode {
                        RouteMode::Path => RouteMode::Lens(self.pane.resource_tab.default_route()),
                        RouteMode::Lens(_) => RouteMode::Path,
                    };
                    switched_mode_host = Some(self.pane.host_id.clone());
                } else if i.key_pressed(Key::OpenBracket) {
                    self.pane.go_back();
                } else if i.key_pressed(Key::CloseBracket) {
                    self.pane.go_forward();
                } else if i.key_pressed(Key::Slash) {
                    self.pane.focus_search_requested = true;
                }
            });
            if let Some(hid) = switched_mode_host {
                self.rebuild_pane_for_host(&hid);
            }
            if previous_tab != self.pane.resource_tab && self.pane.is_in_changes() {
                self.sync_changes_context();
            }
        }

        self.toasts
            .retain(|t| t.created_at.elapsed() < Duration::from_secs(5));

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
                            ui.label(
                                RichText::new(tr!(hosts))
                                    .size(10.5)
                                    .strong()
                                    .color(theme.text_faint),
                            );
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
                                        self.open_ssh_picker();
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);

                        let hosts_order = self.hosts_order.clone();
                        let active_host_id = self.pane.host_id.clone();
                        let cur_rt = self.pane.resource_tab;
                        let mut nav_req: Option<(HostId, ResourceTab)> = None;
                        let mut toggle_host: Option<HostId> = None;

                        egui::ScrollArea::vertical()
                            .id_salt("sidebar_hosts_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for hid in &hosts_order {
                                    let Some(host) = self.hosts.get(hid) else {
                                        continue;
                                    };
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
                                            AgentStatus::Fallback(_)
                                            | AgentStatus::Missing
                                            | AgentStatus::Outdated(_)
                                            | AgentStatus::DebugBuild(_)
                                            | AgentStatus::Unverified(_)
                                            | AgentStatus::Newer(_) => Some(theme.warn),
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
                                        toggle_host = Some(hid.clone());
                                    }

                                    if is_expanded {
                                        let snap = host.telemetry_history.latest();
                                        let (disk_str, disk_col) = if let Some(vol) =
                                            snap.and_then(|s| s.volumes.first())
                                        {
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
                            }
                        }
                        if let Some((hid, rt)) = nav_req {
                            self.navigate_host_resource(hid, rt);
                        }
                    });
            });

        self.sync_snapshots();
        if !self.snapshots.inspecting() && !self.collector.is_empty() {
            let total_bytes: u64 = self.collector.iter().map(|c| c.bytes).sum();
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
                            RichText::new(format!(tr!(staged_fmt), format_bytes(total_bytes)))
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
                                            format_bytes(item.bytes)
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

        if self.show_inspector && !self.snapshots.inspecting() {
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
                        match render_inspector(
                            ui,
                            &self.pane,
                            host,
                            &self.change,
                            &self.engine,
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

        self.render_modals(ctx, &theme);
        paint_lens_drag_ghost(ctx, &theme);

        if !self.toasts.is_empty() {
            egui::Area::new(egui::Id::unique("heft_toasts"))
                .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -16.0))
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
                                ui.label(RichText::new(&toast.text).size(12.0).color(theme.text));
                            });
                    }
                });
        }
    }
}

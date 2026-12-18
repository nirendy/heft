use crate::settings::{AppSettings, default_settings_path, load_settings, save_settings};
use crate::state::{
    AddExclusionModal, AddRuleModal, AddSshModal, ChangeModeState, CollectorItem,
    CommandPaletteState, ConfirmDeleteModal, ConfirmKillModal, DiskSubPage, DiskViewMode,
    HostRuntimeState, LensStudioState, NewDimensionModal, PaneState, ResourceTab, RouteMode,
    SaveSnapshotModal, SettingsSection, TelemetrySubPage, ToastMessage, paint_lens_drag_ghost,
    rebuild_diff_vtree, rebuild_pane_disk_tree, rebuild_pane_process_tree,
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
use crate::views::telemetry::{
    TelemetryAction, render_telemetry_cleanup_view, render_telemetry_view,
};
use crate::worker::{SnapshotSlot, WorkerCommand, WorkerEvent, WorkerHandle, spawn_worker};
use eframe::egui::{self, Align2, CursorIcon, Key, Modifiers, RichText, Sense, Stroke, Vec2};
use heft_core::format::format_bytes;
use heft_core::safety::evaluate_path_safety;
use heft_core::snapshot::{ChangeResource, HostSnapshot, SnapshotScope};
use heft_lenses::{
    DimensionDef, DimensionPolicy, LensConfig, LensEngine, LensViewDef, ProcessMetric,
    ResourceKind, starter_config,
};
use heft_remote::hosts::{HostKind, HostProfile, load_hosts_with_discovery, save_custom_hosts};
use heft_remote::provision::AgentStatus;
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
    engine: LensEngine,
    hosts_order: Vec<String>,
    hosts: HashMap<String, HostRuntimeState>,
    expanded_hosts: HashSet<String>,
    host_scan_paths: HashMap<String, String>,
    pane: PaneState,
    collector: Vec<CollectorItem>,
    show_inspector: bool,
    worker: WorkerHandle,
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
    live_scan_seq: u64,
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

        let profiles = load_hosts_with_discovery(
            &settings.resolved_hosts_path(),
            settings.auto_discover_ssh_config,
        );
        let worker = spawn_worker(
            profiles.clone(),
            settings.resolved_snapshots_dir(),
            cc.egui_ctx.clone(),
        );

        let mut hosts_order = Vec::new();
        let mut hosts = HashMap::new();
        let mut host_scan_paths = HashMap::new();
        for p in profiles {
            hosts_order.push(p.id.clone());
            host_scan_paths.insert(p.id.clone(), p.default_scan_path());
            hosts.insert(p.id.clone(), HostRuntimeState::new(p));
        }

        let local_profile = hosts["local"].profile.clone();
        let mut pane = PaneState::new(&local_profile);
        pane.resource_tab = settings.default_tab;
        pane.disk_view_mode = settings.default_disk_view;
        if !settings.default_scan_path.trim().is_empty() {
            pane.scan_path_input = settings.default_scan_path.clone();
            host_scan_paths.insert("local".into(), settings.default_scan_path.clone());
        }
        if let Some(p) = initial_path {
            let s = p.to_string_lossy().into_owned();
            pane.scan_path_input = s.clone();
            pane.resource_tab = ResourceTab::Disk;
            host_scan_paths.insert("local".into(), s);
        }

        configure_fonts(&cc.egui_ctx);
        let theme = theme_for(settings.theme);
        apply_theme(&cc.egui_ctx, &theme);

        let _ = worker.tx.send(WorkerCommand::PollTelemetry {
            host_id: "local".into(),
        });
        let _ = worker.tx.send(WorkerCommand::ListSnapshots);

        let mut expanded_hosts = HashSet::new();
        expanded_hosts.insert("local".to_string());

        let show_inspector = settings.show_inspector_on_startup;
        let now = Instant::now();
        let mut app = Self {
            settings_path,
            settings,
            settings_section: SettingsSection::General,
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
            live_scan_seq: 0,
        };

        if app.pane.resource_tab == ResourceTab::Disk {
            let p = app.pane.scan_path_input.clone();
            app.start_scan("local", &p);
        }

        app
    }

    fn theme(&self) -> Theme {
        theme_for(self.settings.theme)
    }

    fn navigate_host_resource(&mut self, hid: String, tab: ResourceTab) {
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
            self.ensure_remote_agent_if_needed(&hid);
            let _ = self.worker.tx.send(WorkerCommand::PollTelemetry {
                host_id: hid.clone(),
            });
        }

        self.pane.resource_tab = tab;
        if self.pane.is_in_changes() {
            self.sync_changes_context();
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
            (h.live_disk().is_some(), !h.telemetry_history.is_empty())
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

    fn start_scan(&mut self, host_id: &str, path: &str) {
        self.ensure_remote_agent_if_needed(host_id);
        let Some(host) = self.hosts.get_mut(host_id) else {
            return;
        };
        let progress = host.scan.start();
        host.last_error = None;
        let _ = self.worker.tx.send(WorkerCommand::StartDiskScan {
            host_id: host_id.to_string(),
            path: path.to_string(),
            options: self.settings.to_scan_options(),
            lens_cfg: self.lens_cfg.clone(),
            progress,
        });
    }

    fn collect_change(&mut self, host_id: &str, path: String, bytes: u64) {
        if self.change.target_id.is_some()
            || self.change.live_host_id != host_id
            || self.change.is_computing_diff
            || !self
                .change
                .baseline_snapshot
                .as_ref()
                .is_some_and(|baseline| baseline.meta.host_id == host_id)
        {
            self.push_toast(tr!(require_live_scan), true);
            return;
        }
        self.add_to_collector(host_id, path, bytes);
    }

    fn add_to_collector(&mut self, host_id: &str, path: String, bytes: u64) {
        if !self
            .hosts
            .get(host_id)
            .and_then(HostRuntimeState::live_disk)
            .is_some_and(|tree| tree.find_by_path(&path).is_some())
        {
            self.push_toast(tr!(require_live_scan), true);
            return;
        }
        let home = if host_id == "local" {
            Some(self.lens_cfg.home.as_str())
        } else {
            None
        };
        let safety = evaluate_path_safety(&path, home);
        if let heft_core::safety::SafetyVerdict::Protected(reason) = &safety {
            self.push_toast(
                format!(tr!(protected_path_blocked_fmt), reason = reason),
                true,
            );
            return;
        }
        if self
            .collector
            .iter()
            .any(|item| item.host_id == host_id && item.path == path)
        {
            return;
        }
        self.collector.push(CollectorItem {
            host_id: host_id.to_string(),
            path,
            bytes,
            safety,
        });
    }

    fn rebuild_pane_for_host(&mut self, host_id: &str) {
        let Some(host) = self.hosts.get(host_id) else {
            return;
        };
        if self.pane.host_id != host_id {
            return;
        }
        let disk_tree = host.disk_tree.clone();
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
            let Some(tree) = host.live_disk() else {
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
                    let disk_opt = h.live_disk().map(Arc::as_ref);
                    let tel_opt = h.telemetry_history.latest().cloned();
                    if disk_opt.is_some() || tel_opt.is_some() {
                        let live_scope = SnapshotScope::from_parts(
                            disk_opt.is_some() && before.meta.includes_disk(),
                            tel_opt.is_some(),
                            tel_opt.is_some(),
                        );
                        let live = Arc::new(HostSnapshot::capture(
                            &h.profile.id,
                            &h.profile.label,
                            tr!(live_current_state),
                            heft_core::snapshot::CaptureData {
                                disk: disk_opt,
                                telemetry: tel_opt,
                                telemetry_history: vec![],
                            },
                            live_scope,
                            0,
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
                self.engine = engine;
                let ids = self.hosts_order.clone();
                for id in ids {
                    self.rebuild_pane_for_host(&id);
                    if let Some(tree) = self.hosts.get(&id).and_then(|h| h.disk_tree.clone()) {
                        let _ = self.worker.tx.send(WorkerCommand::RecomputeAudit {
                            host_id: id,
                            tree,
                            lens_cfg: self.lens_cfg.clone(),
                        });
                    }
                }
                rebuild_diff_vtree(&mut self.change, &self.engine);
            }
            Err(err) => {
                self.push_toast(format!(tr!(lens_rule_error_fmt), err = err), true);
            }
        }
    }

    fn ensure_remote_agent_if_needed(&mut self, host_id: &str) {
        if !self.settings.auto_provision_remote_agent {
            return;
        }
        if let Some(h) = self.hosts.get_mut(host_id)
            && h.profile.is_remote()
            && matches!(h.agent_status, AgentStatus::Unknown)
        {
            h.agent_status = AgentStatus::Installing(tr!(connecting).into());
            let _ = self.worker.tx.send(WorkerCommand::EnsureAgent {
                host_id: host_id.to_string(),
            });
        }
    }

    fn drain_worker_events(&mut self) {
        while let Ok(evt) = self.worker.rx.try_recv() {
            match evt {
                WorkerEvent::AgentStatusUpdate { host_id, status } => {
                    let msg = match &status {
                        AgentStatus::Ready(_) => {
                            Some(format!(tr!(heft_agent_ready_on_fmt), host_id = host_id))
                        }
                        AgentStatus::Fallback(reason) => Some(format!("{host_id}: {reason}")),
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
                WorkerEvent::DiskScanPartial {
                    ticket,
                    host_id,
                    tree,
                } => {
                    let Some(h) = self.hosts.get_mut(&host_id) else {
                        continue;
                    };
                    if !h.scan.accepts(&ticket) {
                        continue;
                    }

                    h.preview(tree);
                    self.rebuild_pane_for_host(&host_id);
                }
                WorkerEvent::DiskScanComplete {
                    ticket,
                    host_id,
                    tree,
                    used_agent,
                    cleanables,
                    audit,
                } => {
                    let Some(h) = self.hosts.get_mut(&host_id) else {
                        continue;
                    };
                    if !h.complete_scan(&ticket, tree) {
                        continue;
                    }

                    h.scan_used_agent = used_agent;

                    h.cleanables = cleanables;
                    h.audit = audit;
                    self.rebuild_pane_for_host(&host_id);
                    self.live_scan_seq = self.live_scan_seq.wrapping_add(1);
                    self.change.last_diff_pair = None;
                    self.maybe_dispatch_diff();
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
                    if !h.scan.finish(&ticket) {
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
                    let procs = snapshot.processes.clone();
                    if let Some(h) = self.hosts.get_mut(&host_id) {
                        h.telemetry_history.push(snapshot);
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
                    if self.pane.is_in_changes()
                        && self.change.target_id.is_none()
                        && self.change.live_host_id == host_id
                        && self
                            .change
                            .baseline_snapshot
                            .as_ref()
                            .is_some_and(|s| !s.meta.includes_disk())
                    {
                        self.maybe_dispatch_diff();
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
                WorkerEvent::ActionComplete {
                    host_id,
                    outcome,
                    refresh_telemetry,
                } => {
                    self.push_toast(&outcome.message, !outcome.ok);
                    if outcome.ok && refresh_telemetry {
                        let _ = self
                            .worker
                            .tx
                            .send(WorkerCommand::PollTelemetry { host_id });
                    } else if outcome.ok {
                        self.collector.retain(|item| item.host_id != host_id);
                        let scan_path = self
                            .host_scan_paths
                            .get(&host_id)
                            .cloned()
                            .unwrap_or_else(|| self.pane.scan_path_input.clone());
                        self.start_scan(&host_id, &scan_path);
                    }
                }
                WorkerEvent::AuditReady {
                    host_id,
                    tree,
                    audit,
                } => {
                    if let Some(h) = self.hosts.get_mut(&host_id)
                        && h.disk_tree
                            .as_ref()
                            .is_some_and(|current| Arc::ptr_eq(current, &tree))
                    {
                        h.audit = Some(audit);
                    }
                }
                WorkerEvent::SnapshotsListed(list) => {
                    self.change.snapshots = list;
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
                        self.maybe_dispatch_diff();
                    }
                }
                WorkerEvent::SnapshotLoaded { slot, snapshot } => match slot {
                    SnapshotSlot::Baseline => {
                        if self.change.baseline_id.as_ref() != Some(&snapshot.meta.id) {
                            continue;
                        }
                        self.change.baseline_snapshot = Some(snapshot);
                        self.change.last_diff_pair = None;
                        self.maybe_dispatch_diff();
                    }
                    SnapshotSlot::Target => {
                        if self.change.target_id.as_ref() != Some(&snapshot.meta.id) {
                            continue;
                        }
                        self.change.target_snapshot = Some(snapshot);
                        self.change.last_diff_pair = None;
                        self.maybe_dispatch_diff();
                    }
                    SnapshotSlot::LoadIntoDisk => {
                        let label = snapshot.meta.label.clone();
                        if let Some(ref disk) = snapshot.disk {
                            let root = disk.root_path.clone();
                            let hid = self.pane.host_id.clone();
                            if !self.hosts.get_mut(&hid).is_some_and(|host| {
                                host.inspect_saved(&snapshot.meta.host_id, disk)
                            }) {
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

    fn poll_active_hosts_periodically(&mut self) {
        let now = Instant::now();
        let local_interval = Duration::from_millis(self.settings.local_poll_interval_ms.max(500));
        if now.duration_since(self.last_telemetry_poll) >= local_interval {
            self.last_telemetry_poll = now;
            let _ = self.worker.tx.send(WorkerCommand::PollTelemetry {
                host_id: "local".into(),
            });
        }

        let remote_interval =
            Duration::from_millis(self.settings.remote_poll_interval_ms.max(1000));
        if now.duration_since(self.last_remote_poll) >= remote_interval {
            self.last_remote_poll = now;
            let active_hid = self.pane.host_id.clone();
            let in_overview = self.pane.resource_tab == ResourceTab::Overview;
            let remote_targets: Vec<String> = self
                .hosts_order
                .iter()
                .filter(|hid| {
                    self.hosts.get(*hid).is_some_and(|h| {
                        h.profile.is_remote()
                            && ((!in_overview && **hid == active_hid)
                                || (!h.telemetry_history.is_empty() && h.last_error.is_none()))
                    })
                })
                .cloned()
                .collect();
            for hid in remote_targets {
                let _ = self
                    .worker
                    .tx
                    .send(WorkerCommand::PollTelemetry { host_id: hid });
            }
        }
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
                            OverviewAction::PollHost(target_hid) => {
                                self.ensure_remote_agent_if_needed(&target_hid);
                                let _ = self.worker.tx.send(WorkerCommand::PollTelemetry {
                                    host_id: target_hid,
                                });
                            }
                            OverviewAction::RefreshAllHosts => {
                                for hid in self.hosts_order.clone() {
                                    self.ensure_remote_agent_if_needed(&hid);
                                    let _ = self
                                        .worker
                                        .tx
                                        .send(WorkerCommand::PollTelemetry { host_id: hid });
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
                            .unwrap_or_else(|| host_id.clone());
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
                                    tr!(changes).to_string(),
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
                                        self.change.resource = ChangeResource::Disk;
                                        self.change.last_diff_pair = None;
                                        self.maybe_dispatch_diff();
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
                            .unwrap_or_else(|| host_id.clone());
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
                                        match render_telemetry_view(
                                            ui,
                                            &mut pane,
                                            host,
                                            &self.engine,
                                            theme,
                                        ) {
                                            TelemetryAction::None => {}
                                            TelemetryAction::PollNow => {
                                                let _ = self.worker.tx.send(
                                                    WorkerCommand::PollTelemetry {
                                                        host_id: host_id.clone(),
                                                    },
                                                );
                                            }
                                            TelemetryAction::RequestSignal { proc_info, force } => {
                                                let safety =
                                                    heft_core::safety::evaluate_process_safety(
                                                        &proc_info,
                                                    );
                                                self.confirm_kill = Some(ConfirmKillModal {
                                                    host_id: host_id.clone(),
                                                    proc_info,
                                                    force,
                                                    safety,
                                                });
                                            }
                                        }
                                    }
                                }
                            }
                            TelemetrySubPage::Cleanup => {
                                if let Some(host) = self.hosts.get(&host_id) {
                                    match render_telemetry_cleanup_view(
                                        ui, &mut pane, host, is_cpu, theme,
                                    ) {
                                        TelemetryAction::None => {}
                                        TelemetryAction::PollNow => {
                                            let _ =
                                                self.worker.tx.send(WorkerCommand::PollTelemetry {
                                                    host_id: host_id.clone(),
                                                });
                                        }
                                        TelemetryAction::RequestSignal { proc_info, force } => {
                                            let safety = heft_core::safety::evaluate_process_safety(
                                                &proc_info,
                                            );
                                            self.confirm_kill = Some(ConfirmKillModal {
                                                host_id: host_id.clone(),
                                                proc_info,
                                                force,
                                                safety,
                                            });
                                        }
                                    }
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
                                    if let Some(ref tree) = host.disk_tree {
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
                                    self.engine = eng;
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
                            SettingsAction::RemoveCustomHost(rm_id) => {
                                self.hosts.remove(&rm_id);
                                self.hosts_order.retain(|id| id != &rm_id);
                                self.expanded_hosts.remove(&rm_id);
                                let _ = self
                                    .worker
                                    .tx
                                    .send(WorkerCommand::UnregisterHost(rm_id.clone()));
                                if pane.host_id == rm_id {
                                    pane.host_id = "local".into();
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
        let disk_tree = host.disk_tree.clone();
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
        host_id: &str,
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
                    (h.live_disk().is_some(), !h.telemetry_history.is_empty())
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
                self.change.live_host_id = host_id.to_string();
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
                self.change.live_host_id = host_id.to_string();
                enter_changes(pane, resource);
                self.maybe_dispatch_diff();
            }
        }
    }

    fn render_resource_changes(
        &mut self,
        ui: &mut egui::Ui,
        pane: &mut PaneState,
        host_id: &str,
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
                    (h.live_disk().is_some(), !h.telemetry_history.is_empty())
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
                                let id = format!(tr!(ssh_fmt), target);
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
                                if !self.hosts.contains_key(&id) {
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
                (h.live_disk().is_some(), !h.telemetry_history.is_empty())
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

        if let Some(modal) = self.confirm_delete.clone() {
            let total_bytes: u64 = modal.items.iter().map(|i| i.bytes).sum();
            let title = if modal.permanent {
                tr!(confirm_permanent_delete)
            } else {
                tr!(confirm_move_to_trash)
            };
            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(format!(
                            tr!(item_s_on_fmt),
                            if modal.permanent {
                                tr!(permanently_delete)
                            } else {
                                tr!(move_to_trash)
                            },
                            modal.items.len(),
                            modal.host_id,
                            format_bytes(total_bytes)
                        ))
                        .strong()
                        .color(if modal.permanent {
                            theme.danger
                        } else {
                            theme.text
                        }),
                    );
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .max_height(200.0)
                        .show(ui, |ui| {
                            for item in &modal.items {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&item.path).size(11.5));
                                    if item.safety.is_caution() {
                                        badge(
                                            ui,
                                            tr!(caution),
                                            with_alpha(theme.warn, 0.24),
                                            theme.warn,
                                        );
                                    }
                                });
                            }
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let style = if modal.permanent {
                            PillStyle::Danger
                        } else {
                            PillStyle::Primary
                        };
                        if pill_button(
                            ui,
                            ui.scope_id().with("exec_delete_confirm"),
                            if modal.permanent {
                                tr!(delete_permanently)
                            } else {
                                tr!(move_to_trash)
                            },
                            false,
                            style,
                            theme,
                        )
                        .clicked()
                        {
                            let paths: Vec<String> =
                                modal.items.iter().map(|i| i.path.clone()).collect();
                            let _ = self.worker.tx.send(WorkerCommand::DeletePaths {
                                host_id: modal.host_id.clone(),
                                paths,
                                permanent: modal.permanent,
                            });
                            self.confirm_delete = None;
                        }
                        if ui.button(tr!(cancel)).clicked() {
                            self.confirm_delete = None;
                        }
                    });
                });
        }

        if let Some(modal) = self.confirm_kill.clone() {
            egui::Window::new(tr!(confirm_process_signal))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(format!(
                            tr!(send_to_pid_on_fmt),
                            if modal.force {
                                tr!(sigkill_force)
                            } else {
                                tr!(sigterm)
                            },
                            modal.proc_info.name,
                            modal.proc_info.pid,
                            modal.host_id
                        ))
                        .strong(),
                    );
                    if let Some(reason) = modal.safety.reason() {
                        ui.label(RichText::new(reason).size(11.5).color(theme.warn));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if pill_button(
                            ui,
                            ui.scope_id().with("exec_kill_confirm"),
                            if modal.force {
                                tr!(force_kill)
                            } else {
                                tr!(terminate)
                            },
                            false,
                            PillStyle::Danger,
                            theme,
                        )
                        .clicked()
                        {
                            let _ = self.worker.tx.send(WorkerCommand::SignalProcess {
                                host_id: modal.host_id.clone(),
                                proc_info: modal.proc_info.clone(),
                                force: modal.force,
                            });
                            self.confirm_kill = None;
                        }
                        if ui.button(tr!(cancel)).clicked() {
                            self.confirm_kill = None;
                        }
                    });
                });
        }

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
                        SwitchHost(String),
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
                            && let Some(ref tree) = h.disk_tree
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
            let mut switched_mode_host: Option<String> = None;
            let mut enter_changes = false;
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
                    self.pane.disk_view_mode = match self.pane.disk_view_mode {
                        DiskViewMode::Sunburst => DiskViewMode::Treemap,
                        DiskViewMode::Treemap => DiskViewMode::Explorer,
                        DiskViewMode::Explorer => DiskViewMode::Sunburst,
                    };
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
                if self.pane.is_in_changes() {
                    enter_changes = true;
                }
            });
            if let Some(hid) = switched_mode_host {
                self.rebuild_pane_for_host(&hid);
            }
            if enter_changes {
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
                                                self.open_save_snapshot_modal(SnapshotScope::all());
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
                            heft_ui::icons::NavItem {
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
                            heft_ui::icons::NavItem {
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
                                        self.add_ssh.open = true;
                                    }
                                },
                            );
                        });
                        ui.add_space(4.0);

                        let hosts_order = self.hosts_order.clone();
                        let active_host_id = self.pane.host_id.clone();
                        let cur_rt = self.pane.resource_tab;
                        let mut nav_req: Option<(String, ResourceTab)> = None;
                        let mut toggle_host: Option<String> = None;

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
                                        } else if let Some(ref tree) = host.disk_tree {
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
                                                heft_ui::icons::NavItem {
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
                                    let _ = self
                                        .worker
                                        .tx
                                        .send(WorkerCommand::PollTelemetry { host_id: hid });
                                }
                            }
                        }
                        if let Some((hid, rt)) = nav_req {
                            self.navigate_host_resource(hid, rt);
                        }
                    });
            });

        if !self.collector.is_empty() {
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
                                let items: Vec<CollectorItem> = self
                                    .collector
                                    .iter()
                                    .filter(|i| i.host_id == active_host_id)
                                    .cloned()
                                    .collect();
                                if !items.is_empty() {
                                    self.confirm_delete = Some(ConfirmDeleteModal {
                                        host_id: active_host_id.clone(),
                                        permanent: true,
                                        items,
                                    });
                                }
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
                                let items: Vec<CollectorItem> = self
                                    .collector
                                    .iter()
                                    .filter(|i| i.host_id == active_host_id)
                                    .cloned()
                                    .collect();
                                if !items.is_empty() {
                                    if self.settings.confirm_before_trash
                                        || active_host_id != "local"
                                        || items.iter().any(|item| item.safety.is_caution())
                                    {
                                        self.confirm_delete = Some(ConfirmDeleteModal {
                                            host_id: active_host_id.clone(),
                                            permanent: false,
                                            items,
                                        });
                                    } else {
                                        let paths: Vec<String> =
                                            items.into_iter().map(|i| i.path).collect();
                                        let _ = self.worker.tx.send(WorkerCommand::DeletePaths {
                                            host_id: active_host_id.clone(),
                                            paths,
                                            permanent: false,
                                        });
                                    }
                                }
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

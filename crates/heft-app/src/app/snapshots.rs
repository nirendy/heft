use super::HeftApp;
use crate::state::{
    DiskSubPage, HostRuntimeState, PaneState, ResourceTab, RouteMode, TelemetrySubPage,
};
use crate::views::disk_view::{DiskViewAction, render_disk_view};
use egui::Ui;
use heft_application::comparison::{
    Evidence, Pair, Projection, ReadError, Request, Selection, SnapshotReader, Target, Update,
};
use heft_core::{
    HostId,
    format::format_bytes,
    snapshot::{ChangeResource, HostSnapshot},
};
use heft_ui::{Theme, tr};

pub(super) struct Snapshots {
    reader: SnapshotReader,
    revision: u64,
    comparison: Option<Selection>,
    opened: Option<Inspection>,
}

impl Snapshots {
    pub(super) fn new(ctx: egui::Context) -> Self {
        Self {
            reader: SnapshotReader::new(move || ctx.request_repaint()),
            revision: 0,
            comparison: None,
            opened: None,
        }
    }

    pub(super) fn inspecting(&self) -> bool {
        self.opened.is_some()
    }

    pub(super) fn refresh(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.comparison = None;
        self.opened = None;
        self.reader.cancel();
    }
}

impl HeftApp {
    pub(super) fn open_snapshot(
        &mut self,
        pane: &mut PaneState,
        id: String,
        resource: ChangeResource,
    ) {
        self.request_inspection(id, pane.host_id.clone(), resource);
        pane.resource_tab = match resource {
            ChangeResource::Disk => {
                pane.disk_sub_page = DiskSubPage::Explore;
                ResourceTab::Disk
            }
            ChangeResource::Cpu => {
                pane.cpu_sub_page = TelemetrySubPage::Live;
                ResourceTab::Cpu
            }
            ChangeResource::Memory => {
                pane.mem_sub_page = TelemetrySubPage::Live;
                ResourceTab::Memory
            }
        };
    }

    pub(super) fn request_inspection(
        &mut self,
        id: String,
        host: HostId,
        resource: ChangeResource,
    ) {
        self.snapshots.comparison = None;
        self.change.clear_result();
        self.snapshots.reader.start(
            self.applied_snapshot_directory.clone(),
            self.snapshots.revision,
            Request::Open {
                id: id.clone(),
                host: host.clone(),
                resource,
            },
        );
        self.snapshots.opened = Some(Inspection {
            id,
            host,
            resource,
            content: None,
        });
    }

    pub(super) fn sync_snapshots(&mut self) {
        if let Some(open) = &self.snapshots.opened
            && !open.matches(&self.pane)
        {
            self.snapshots.opened = None;
            self.snapshots.reader.cancel();
            self.maybe_open_saved_disk();
        }
        if self.pane.is_in_changes() && !self.change.show_manager {
            self.select_comparison();
        } else if self.snapshots.comparison.take().is_some() {
            self.snapshots.reader.cancel();
            self.change.clear_result();
        }
        let Some(result) = self.snapshots.reader.take() else {
            return;
        };
        self.change.is_computing_diff = false;
        match result {
            Ok(Evidence::Opened {
                snapshot,
                tree: projected,
            }) => {
                if let Some(open) = &mut self.snapshots.opened
                    && let Some(live) = self.hosts.get(&open.host)
                {
                    let mut saved = HostRuntimeState::new(live.profile.clone());
                    let mut pane = PaneState::new(&live.profile);
                    pane.resource_tab = self.pane.resource_tab;
                    pane.disk_view_mode = self.pane.disk_view_mode;
                    let mut snapshot = *snapshot;
                    if open.resource == ChangeResource::Disk
                        && saved.scan.inspect_saved(&mut snapshot)
                    {
                        pane.scan_path_input = snapshot.meta.root_path.clone();
                        pane.virtual_tree = projected;
                        pane.tree_version = 1;
                    }
                    open.content = Some(Box::new(SavedPage {
                        saved,
                        pane,
                        snapshot,
                    }));
                }
            }
            Ok(Evidence::Compared {
                diff,
                tree,
                focus,
                summary,
            }) => {
                self.change.error = None;
                self.change.diff = Some(diff);
                self.change.diff_vtree = Some(tree);
                self.change.summary = summary;
                self.change.tree_version = self.change.tree_version.wrapping_add(1);
                self.change.current_vid = focus;
                self.change.selected_vid = Some(focus);
                self.change.treemap_focus_idx = 0;
                self.change.nav_back.clear();
                self.change.nav_forward.clear();
            }
            Err(error) => {
                let message = match error {
                    ReadError::Archive { id, diagnostic } => {
                        format!(tr!(archive_failed), id = id, diagnostic = diagnostic)
                    }
                    ReadError::Missing(resource) => {
                        format!(tr!(missing_evidence), resource.label())
                    }
                    ReadError::WrongHost => tr!(wrong_snapshot_host).into(),
                    ReadError::DifferentRoots => tr!(different_roots).into(),
                    ReadError::Interrupted => tr!(snapshot_interrupted).into(),
                };
                if self.snapshots.opened.take().is_some() {
                    self.push_toast(message, true);
                } else {
                    self.change.clear_result();
                    self.change.error = Some(message);
                }
            }
        }
        if self.snapshots.comparison.is_some() {
            self.select_comparison();
        }
    }

    fn select_comparison(&mut self) {
        let resource = match self.pane.resource_tab {
            ResourceTab::Cpu => ChangeResource::Cpu,
            ResourceTab::Memory => ChangeResource::Memory,
            _ => ChangeResource::Disk,
        };
        let state = &mut self.change;
        if state.resource != resource {
            state.resource = resource;
            state.route_mode = RouteMode::Path;
        }
        let Some(baseline) = &state.baseline_id else {
            self.snapshots.reader.cancel();
            self.snapshots.comparison = None;
            state.clear_result();
            return;
        };
        let live = self.hosts.get(&state.live_host_id);
        let revision = if state.target_id.is_some() {
            None
        } else {
            live.and_then(|host| match resource {
                ChangeResource::Disk => host.scan.live_disk().map(|_| host.disk_revision),
                _ => host
                    .telemetry_history
                    .latest()
                    .map(|_| host.telemetry_revision),
            })
        };
        let pair = Pair {
            baseline: baseline.clone(),
            target: state.target_id.clone(),
            host: state.live_host_id.clone(),
            resource,
        };
        let key = Selection {
            pair,
            revision,
            metric: state.metric,
            route: match &state.route_mode {
                RouteMode::Path => None,
                RouteMode::Lens(route) => Some(route.clone()),
            },
        };
        let update = key.update(
            self.snapshots.comparison.as_ref(),
            self.snapshots.reader.is_busy(),
        );
        if matches!(update, Update::Unchanged | Update::Defer) {
            return;
        }
        let view = Projection {
            resource,
            metric: state.metric,
            lens: key.route.clone().map(|route| (route, self.engine.clone())),
            focus: state
                .diff_vtree
                .as_ref()
                .and_then(|t| t.get(state.current_vid))
                .map(|n| n.address.clone()),
        };
        self.snapshots.comparison = Some(key);
        let request = if update == Update::Project
            && let Some(diff) = &state.diff
        {
            Request::Project {
                diff: diff.clone(),
                view,
            }
        } else {
            let target = if let Some(id) = &state.target_id {
                Target::Saved(id.clone())
            } else if let Some(target) = live.and_then(|host| {
                let label = tr!(live_current_state).to_owned();
                match resource {
                    ChangeResource::Disk => host
                        .scan
                        .live_disk()
                        .cloned()
                        .map(|tree| Target::Disk { label, tree }),
                    _ => host
                        .telemetry_history
                        .latest_shared()
                        .map(|sample| Target::Sample { label, sample }),
                }
            }) {
                target
            } else {
                self.snapshots.reader.cancel();
                state.clear_result();
                state.error = Some(format!(tr!(missing_evidence), resource.label()));
                return;
            };
            Request::Compare {
                baseline: baseline.clone(),
                target,
                view,
            }
        };
        if update != Update::Refresh {
            state.clear_result();
            state.is_computing_diff = true;
        }
        self.snapshots.reader.start(
            self.applied_snapshot_directory.clone(),
            self.snapshots.revision,
            request,
        );
    }

    pub(super) fn show_inspection(&mut self, ui: &mut Ui, theme: &Theme) -> bool {
        let Some(open) = &mut self.snapshots.opened else {
            return false;
        };
        let mut close = false;
        let mut compare = false;
        ui.horizontal_wrapped(|ui| {
            ui.heading(self.pane.resource_tab.label());
            ui.label(tr!(read_only_snapshot));
            if let Some(page) = &open.content {
                ui.strong(&page.snapshot.meta.label);
                if let Some(dt) =
                    chrono::DateTime::from_timestamp_millis(page.snapshot.meta.created_at_ms)
                {
                    ui.label(
                        dt.with_timezone(&chrono::Local)
                            .format(tr!(snapshot_date))
                            .to_string(),
                    );
                }
                ui.label(&page.snapshot.meta.host_name);
            }
            close = ui.button(tr!(return_to_live)).clicked();
            compare = ui.button(tr!(compare)).clicked();
        });
        ui.separator();
        if compare || close {
            if compare {
                self.change.show_manager = false;
                self.change.baseline_id = Some(open.id.clone());
                self.change.target_id = None;
                self.change.live_host_id = open.host.clone();
                match open.resource {
                    ChangeResource::Disk => self.pane.disk_sub_page = DiskSubPage::Changes,
                    ChangeResource::Cpu => self.pane.cpu_sub_page = TelemetrySubPage::Changes,
                    ChangeResource::Memory => self.pane.mem_sub_page = TelemetrySubPage::Changes,
                }
            }
            self.snapshots.reader.cancel();
            self.snapshots.opened = None;
            ui.ctx().request_repaint();
        } else if let Some(page) = &mut open.content {
            if open.resource == ChangeResource::Disk {
                ui.label(&page.pane.scan_path_input);
                if let DiskViewAction::StartScan(path) =
                    render_disk_view(ui, &mut page.pane, &page.saved, &self.engine, theme)
                {
                    let host = open.host.clone();
                    self.snapshots.opened = None;
                    self.host_scan_paths.insert(host.clone(), path.clone());
                    self.pane.scan_path_input = path.clone();
                    self.start_scan(&host, &path);
                }
            } else {
                page.telemetry(ui, open.resource);
            }
        } else {
            ui.spinner();
        }
        true
    }
}

struct Inspection {
    id: String,
    host: HostId,
    resource: ChangeResource,
    content: Option<Box<SavedPage>>,
}
impl Inspection {
    fn matches(&self, pane: &PaneState) -> bool {
        pane.host_id == self.host
            && match self.resource {
                ChangeResource::Disk => {
                    pane.resource_tab == ResourceTab::Disk
                        && pane.disk_sub_page == DiskSubPage::Explore
                }
                ChangeResource::Cpu => {
                    pane.resource_tab == ResourceTab::Cpu
                        && pane.cpu_sub_page == TelemetrySubPage::Live
                }
                ChangeResource::Memory => {
                    pane.resource_tab == ResourceTab::Memory
                        && pane.mem_sub_page == TelemetrySubPage::Live
                }
            }
    }
}
struct SavedPage {
    saved: HostRuntimeState,
    pane: PaneState,
    snapshot: HostSnapshot,
}
impl SavedPage {
    fn telemetry(&mut self, ui: &mut Ui, resource: ChangeResource) {
        let history = &self.snapshot.telemetry_history;
        let Some(latest) = self.snapshot.telemetry.as_ref() else {
            return;
        };
        let count = history.len()
            - usize::from(
                history
                    .last()
                    .is_some_and(|s| s.timestamp_ms == latest.timestamp_ms),
            );
        let index = self.pane.scrubbed_sample_idx.get_or_insert(count);
        if count > 0 {
            ui.add(egui::Slider::new(index, 0..=count).text(tr!(saved_sample)));
        }
        let sample = if *index == count {
            latest
        } else {
            &history[*index]
        };
        if let Some(dt) = chrono::DateTime::from_timestamp_millis(sample.timestamp_ms) {
            ui.label(dt.with_timezone(&chrono::Local).to_string());
        }
        let cpu = resource == ChangeResource::Cpu;
        let total = if cpu {
            format!(tr!(cpu_fmt_5), sample.cpu.total_pct)
        } else {
            format!(tr!(ram_fmt), format_bytes(sample.memory.used_bytes))
        };
        ui.heading(total);
        ui.separator();
        egui::ScrollArea::vertical().show_rows(ui, 22.0, sample.processes.len(), |ui, rows| {
            for p in &sample.processes[rows] {
                ui.horizontal(|ui| {
                    ui.monospace(format!("{:>7}", p.pid));
                    ui.label(&p.name);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.strong(if cpu {
                            format!("{:.1}%", p.cpu_pct)
                        } else {
                            format_bytes(p.effective_memory_bytes())
                        });
                    });
                });
            }
        });
    }
}

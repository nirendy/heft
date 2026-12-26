use super::HeftApp;
use crate::scan_history::{History, Outcome};
use chrono::{DateTime, Local};
use egui::{Context, Ui};
use heft_application::{SnapshotSlot, WorkerCommand};
use heft_core::{HostId, Resource, format::format_bytes, snapshot::SnapshotMeta};
use heft_scanner::ScanOptions;
use heft_ui::tr;

pub(super) enum Dialog {
    Scope(Scope),
    History(HostId),
}

pub(super) struct Scope {
    host: HostId,
    path: String,
    options: ScanOptions,
    excluded: String,
}

fn timestamp(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms)
        .map(|time| {
            time.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S %:z")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}

fn resolve_scope(path: &str, home: Option<&str>) -> String {
    use heft_core::format::{expand_home, normalize_path};
    let path = normalize_path(path);
    home.map_or_else(|| path.clone(), |h| normalize_path(&expand_home(&path, h)))
}

fn valid_path(path: &str) -> bool {
    (path.starts_with('/') || path == "~" || path.starts_with("~/"))
        && !path.contains(['\n', '\r', '\0'])
        && !path.split('/').any(|s| matches!(s, "." | ".."))
}

impl HeftApp {
    pub(super) fn finish_scan(&mut self, host: &HostId, outcome: Outcome) {
        if let Err(error) =
            self.scan_history
                .finish(&heft_config::directory().join("scan-runs"), host, outcome)
        {
            self.push_toast(format!(tr!(scan_write_error), error), true);
        }
    }

    pub(super) fn launch_scan(
        &mut self,
        host: &HostId,
        path: &str,
        options: ScanOptions,
        inside: bool,
    ) {
        if self.hosts.get(host).is_some_and(|h| h.scan.running()) {
            self.push_toast(tr!(scan_busy).to_owned(), true);
            return;
        }
        self.ensure_remote_agent_if_needed(host);
        let lenses = self.lenses_for(host).clone();
        let Some(state) = self.hosts.get_mut(host) else {
            return;
        };
        state.last_error = None;
        self.scan_history.begin(host, path, options.clone());
        let start = if inside {
            heft_application::ScanState::start_inside
        } else {
            heft_application::ScanState::start
        };
        if let Err(failure) = start(
            &mut state.scan,
            &self.worker,
            path,
            options,
            lenses.config(),
        ) {
            self.show_scan_failure(host, failure);
        }
    }

    pub(super) fn choose_scan(&mut self, host: &HostId, path: String) {
        let options = self.settings.to_scan_options();
        self.scan_dialog = Some(Dialog::Scope(Scope {
            host: host.clone(),
            path,
            excluded: options.exclude_names.join("\n"),
            options,
        }));
    }

    pub(super) fn render_scan_dialog(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.scan_dialog.take() else {
            return;
        };
        let host = match &dialog {
            Dialog::History(host) => host.clone(),
            Dialog::Scope(scope) => scope.host.clone(),
        };
        let Some(state) = self.hosts.get(&host) else {
            return;
        };
        let running = state.scan.running();
        let base = state.scan.settled_tree().map(|tree| tree.as_ref());
        let home = if host == HostId::LOCAL {
            Some(self.lens_cfg.home.as_str())
        } else {
            state
                .lenses
                .as_ref()
                .map(|engine| engine.config().home.as_str())
        };
        let resolve = |path: &str| resolve_scope(path, home);
        let mut start = false;
        let mut next = None;
        let response = egui::Modal::new(egui::Id::unique("scan_dialog")).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.heading(format!(
                "{} · {}",
                match dialog {
                    Dialog::Scope(_) => tr!(choose_scan),
                    Dialog::History(_) => tr!(scan_history),
                },
                state.profile.label
            ));
            match &mut dialog {
                Dialog::Scope(scope) => {
                    let Some(browse) = self.browse.get(&host) else {
                        return;
                    };
                    let mut selection = browse.selection();
                    let selected = selection.next().and_then(|r| r.item()).filter(|item| {
                        item.entry.kind == heft_core::listing::EntryKind::Folder
                            && selection.next().is_none()
                    });
                    ui.horizontal_wrapped(|ui| {
                        for (label, path) in [
                            (tr!(scan_current), browse.folder.as_str()),
                            (tr!(scan_home), "~"),
                            (tr!(scan_root), "/"),
                        ] {
                            if ui.button(label).clicked() {
                                scope.path = path.into();
                            }
                        }
                        if let Some(item) = selected
                            && ui
                                .button(tr!(scan_selected))
                                .on_hover_text(&item.entry.path)
                                .clicked()
                        {
                            scope.path.clone_from(&item.entry.path);
                        }
                    });
                    ui.add(
                        egui::TextEdit::singleline(&mut scope.path)
                            .desired_width(f32::INFINITY)
                            .hint_text(tr!(scan_input)),
                    );
                    ui.label(tr!(scan_options_once));
                    let options = &mut scope.options;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr!(max_traversal_depth));
                        ui.add(egui::DragValue::new(&mut options.max_depth).range(1..=256));
                        ui.checkbox(&mut options.include_hidden, tr!(include_hidden_files));
                    });
                    if host == HostId::LOCAL {
                        ui.horizontal_wrapped(|ui| {
                            ui.checkbox(&mut options.same_filesystem, tr!(stay_on_same_filesystem));
                            ui.checkbox(
                                &mut options.skip_cloud_storage,
                                tr!(skip_macos_cloudstorage_stubs),
                            );
                        });
                        ui.collapsing(tr!(scan_exclusions), |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut scope.excluded)
                                    .desired_rows(4)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    } else {
                        ui.label(tr!(scan_remote_options));
                    }
                    ui.separator();
                    let resolved = resolve(&scope.path);
                    let path = resolved.as_str();
                    if !valid_path(&scope.path) {
                        ui.label(tr!(scan_input));
                    } else if path == "/" {
                        ui.strong(tr!(fresh_scope));
                    } else if let Some(tree) = base.filter(|tree| tree.covers(path)) {
                        ui.strong(format!(tr!(merge_scope), tree.root_path));
                        if state.scan.inspected_snapshot().is_some() {
                            ui.label(tr!(saved_scope));
                        }
                    } else if base.is_some() {
                        ui.strong(tr!(replace_scope));
                    }
                    ui.label(tr!(scan_scope_note));
                    ui.horizontal(|ui| {
                        start = ui
                            .add_enabled(
                                !running && valid_path(&scope.path),
                                egui::Button::new(tr!(scan_begin)),
                            )
                            .clicked();
                        if ui.button(tr!(cancel)).clicked() {
                            ui.close();
                        }
                    });
                }
                Dialog::History(_) => {
                    next = history_view(
                        ui,
                        &host,
                        &self.scan_history,
                        &self.change.snapshots,
                        running,
                    );
                    if ui.button(tr!(scan_close)).clicked() {
                        ui.close();
                    }
                }
            }
        });
        if start && let Dialog::Scope(scope) = dialog {
            let mut options = scope.options;
            options.exclude_names = scope
                .excluded
                .lines()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            let resolved = resolve(&scope.path);
            let path = resolved.as_str();
            let inside = base.is_some_and(|tree| tree.covers(path));
            self.launch_scan(&host, path, options, inside);
        } else if let Some(action) = next {
            match action {
                HistoryAction::Scope(path, options) => {
                    self.scan_dialog = Some(Dialog::Scope(Scope {
                        host,
                        path,
                        excluded: options.exclude_names.join("\n"),
                        options,
                    }))
                }
                HistoryAction::Open(id) => {
                    let _ = self.worker.tx.send(WorkerCommand::LoadSnapshot {
                        id,
                        slot: SnapshotSlot::LoadIntoDisk,
                    });
                }
            }
        } else if !response.should_close() {
            self.scan_dialog = Some(dialog);
        }
    }
}

enum HistoryAction {
    Scope(String, ScanOptions),
    Open(String),
}

fn history_view(
    ui: &mut Ui,
    host: &HostId,
    history: &History,
    snapshots: &[SnapshotMeta],
    running: bool,
) -> Option<HistoryAction> {
    let mut action = None;
    ui.label(tr!(scan_history_hint));
    ui.label(tr!(scan_accounting));
    ui.label(tr!(allocation_caution));
    if history.unreadable > 0 {
        ui.label(format!(tr!(scan_history_errors), history.unreadable));
    }
    egui::ScrollArea::vertical()
        .max_height(ui.ctx().content_rect().height() * 0.55)
        .show(ui, |ui| {
            ui.strong(tr!(scan_runs));
            if let Some(run) = history.active.get(host) {
                ui.label(format!(
                    "{} · {} · {}",
                    tr!(scanning),
                    timestamp(run.started_ms),
                    run.path
                ));
            }
            let mut runs = history
                .records
                .iter()
                .filter(|r| r.request.host == *host)
                .peekable();
            if runs.peek().is_none() && !running {
                ui.label(tr!(scan_empty));
            }
            for (i, run) in runs.enumerate() {
                let req = &run.request;
                let status = match run.outcome {
                    Outcome::Completed(_) => tr!(scan_finished),
                    Outcome::Cancelled => tr!(scan_cancelled),
                    Outcome::Failed(_) => tr!(scan_failed),
                };
                ui.separator();
                ui.strong(format!("{} · {}", status, timestamp(run.finished_ms)));
                ui.monospace(&req.path);
                if let Outcome::Failed(error) = &run.outcome {
                    ui.label(error);
                }
                if let Outcome::Completed(summary) = &run.outcome {
                    ui.label(format!(
                        tr!(scan_totals),
                        format_bytes(summary.bytes),
                        summary.files
                    ));
                    if summary.root != req.path {
                        ui.label(format!(tr!(scan_results), summary.root));
                    }
                    if let Some(root) = &summary.merged_into {
                        ui.label(format!(tr!(merged_scope), root));
                    }
                    ui.label(match summary.unreadable {
                        Some(count) => {
                            format!(tr!(scan_unreadable), count, summary.skipped_boundaries)
                        }
                        None => format!(tr!(scan_boundary_count), summary.skipped_boundaries),
                    });
                }
                ui.push_id((req.started_ms, i), |ui| {
                    ui.collapsing(
                        format!(tr!(scan_time_fmt), timestamp(req.started_ms)),
                        |ui| {
                            let opts = &req.options;
                            if *host == HostId::LOCAL {
                                ui.label(format!(
                                    tr!(scan_settings_fmt),
                                    opts.max_depth,
                                    opts.include_hidden,
                                    opts.same_filesystem,
                                    opts.skip_cloud_storage
                                ));
                                ui.label(format!(
                                    tr!(scan_excluded_fmt),
                                    opts.exclude_names.join(", ")
                                ));
                            } else {
                                ui.label(format!(
                                    tr!(scan_remote_settings),
                                    opts.max_depth, opts.include_hidden
                                ));
                                ui.label(tr!(scan_remote_options));
                            }
                            if let Outcome::Completed(summary) = &run.outcome {
                                let paths = summary
                                    .unreadable_examples
                                    .iter()
                                    .chain(&summary.boundary_examples);
                                if paths.clone().next().is_some() {
                                    ui.label(tr!(scan_examples));
                                    for path in paths {
                                        ui.monospace(path);
                                    }
                                }
                            }
                            if ui
                                .add_enabled(!running, egui::Button::new(tr!(scan_again)))
                                .clicked()
                            {
                                action = Some(HistoryAction::Scope(
                                    req.path.clone(),
                                    req.options.clone(),
                                ));
                            }
                        },
                    );
                });
            }
            ui.separator();
            ui.strong(tr!(snapshots));
            let mut disks = snapshots
                .iter()
                .filter(|m| m.host_id == *host && m.includes(Resource::Disk))
                .peekable();
            if disks.peek().is_none() {
                ui.label(tr!(scan_snapshot_none));
            }
            for meta in disks {
                ui.separator();
                ui.label(format!(
                    "{} · {}",
                    timestamp(meta.created_at_ms),
                    meta.label
                ));
                ui.monospace(&meta.root_path);
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        tr!(scan_totals),
                        format_bytes(meta.total_bytes),
                        meta.total_files
                    ));
                    if ui
                        .add_enabled(!running, egui::Button::new(tr!(open_in_disk)))
                        .clicked()
                    {
                        action = Some(HistoryAction::Open(meta.id.clone()));
                    }
                });
            }
        });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scope_preserves_names_and_normalizes_before_review() {
        assert_eq!(resolve_scope("~/data ", Some("/host")), "/host/data ");
        assert_eq!(resolve_scope("//", Some("/host")), "/");
        assert_eq!(resolve_scope("~/data", None), "~/data");
        assert!(!valid_path(""));
        assert!(!valid_path("/root/../other"));
        assert!(valid_path("/"));
    }
}

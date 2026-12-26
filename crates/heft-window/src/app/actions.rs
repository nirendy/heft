use super::HeftApp;
use crate::state::{CollectorItem, ConfirmDeleteModal, ConfirmKillModal};
use crate::views::telemetry::TelemetryAction;
use egui::{RichText, Vec2};
use heft_application::WorkerCommand;
use heft_core::HostId;
use heft_core::action::{Action, ActionProgress, ActionReport, ProcessSignal, RemovalMode};
use heft_core::format::{collapse_home, format_bytes};
use heft_core::safety::SafetyVerdict;
use heft_core::tree::FileIdentity;
use heft_ui::{PillStyle, Theme, action_text, badge, pill_button, tr, with_alpha};
use std::sync::Arc;

pub(crate) struct AuthorizedAction {
    host_id: HostId,
    action: Action,
}

impl From<AuthorizedAction> for (HostId, Action) {
    fn from(approval: AuthorizedAction) -> Self {
        (approval.host_id, approval.action)
    }
}

enum Decision {
    Pending,
    Confirm,
    Cancel,
}

pub(super) fn total_size(items: &[CollectorItem]) -> String {
    let known = format_bytes(items.iter().filter_map(|item| item.bytes).sum());
    if items.iter().all(|item| item.bytes.is_some()) {
        known
    } else {
        format!(tr!(at_least_fmt), bytes = known)
    }
}

impl HeftApp {
    pub(super) fn request_removal(&mut self, host_id: &HostId, mode: RemovalMode) {
        let items: Vec<_> = self
            .collector
            .iter()
            .filter(|item| &item.host_id == host_id)
            .cloned()
            .collect();
        if items.is_empty() {
            return;
        }
        let selection = ConfirmDeleteModal {
            host_id: host_id.to_owned(),
            items,
            mode,
        };
        self.ask_or_remove(selection);
    }

    pub(super) fn ask_or_remove(&mut self, selection: ConfirmDeleteModal) {
        if self.requires_confirmation(&selection) {
            self.confirm_delete = Some(selection);
        } else {
            self.submit_removal(selection);
        }
    }

    pub(super) fn finish_action(
        &mut self,
        host_id: HostId,
        progress: &Arc<ActionProgress>,
        outcome: heft_core::action::ActionOutcome,
    ) {
        let message = action_text::outcome(&outcome);
        let finished = self.end_action(progress);
        match outcome {
            Err(_) => {
                if finished.is_some_and(|action| action.is_restore()) {
                    self.undo.cancel();
                }
                self.browse_at(&host_id).refresh_soon();
                self.push_toast(message, true);
            }
            Ok(ActionReport::Signaled { .. }) => {
                self.push_toast(message, false);
                self.request_telemetry(&host_id, self.poll_detail(&host_id));
            }
            Ok(ActionReport::Restored { restored, failures }) => {
                self.push_toast(message, !failures.is_empty());
                if let Err(err) = self.undo.finish(&failures) {
                    self.push_toast(err.to_string(), true);
                }
                if let Some(path) = restored.first().filter(|_| self.browse_visible()) {
                    self.show_in_browse(&host_id, path);
                }
                self.browse_at(&host_id).refresh_soon();
            }
            Ok(ActionReport::Placed {
                change,
                placed,
                failures,
                cancelled,
            }) => {
                self.push_toast(message, cancelled || !failures.is_empty());
                self.show_placed(&host_id, change, &placed);
                self.browse_at(&host_id).refresh_soon();
            }
            Ok(ActionReport::Removal {
                removed,
                failures,
                trashed,
                ..
            }) => {
                self.push_toast(message, !failures.is_empty());
                if !trashed.is_empty() {
                    if let Some(toast) = self.toasts.last_mut() {
                        toast.can_undo = true;
                    }
                    if let Err(err) = self.undo.record(trashed) {
                        self.push_toast(err.to_string(), true);
                    }
                }
                self.browse_at(&host_id).refresh_soon();
                if removed.is_empty() {
                    return;
                }
                self.collector
                    .retain(|item| item.host_id != host_id || !removed.contains(&item.path));
                let lenses = self.lenses_for(&host_id).clone();
                if let Some(host) = self.hosts.get_mut(&host_id) {
                    host.scan.forget(&removed);
                    host.scan.refresh_audit(&self.worker, lenses.config());
                }
                self.live_scan_seq = self.live_scan_seq.wrapping_add(1);
                self.change.last_diff_pair = None;
                self.refresh_open_changes();
            }
        }
    }

    pub(super) fn undo_last(&mut self) {
        for toast in &mut self.toasts {
            toast.can_undo = false;
        }
        match self.undo.begin() {
            Some(items) => self.dispatch(HostId::LOCAL, Action::Restore { items }),
            None => self.push_toast(tr!(nothing_to_undo), false),
        }
    }

    pub(super) fn handle_telemetry_action(&mut self, host_id: &HostId, action: TelemetryAction) {
        match action {
            TelemetryAction::None => {}
            TelemetryAction::PollNow => {
                self.request_telemetry(host_id, super::TelemetryDetail::Full);
            }
            TelemetryAction::EditMark {
                dimension,
                pattern,
                current,
            } => {
                let home = &self.lenses_for(host_id).config().home;
                let pattern = collapse_home(&pattern, home);
                self.edit_mark(dimension, vec![pattern], current);
            }
            TelemetryAction::HideColumn { dimension, hidden } => {
                self.hide_column(dimension, hidden);
            }
            TelemetryAction::NewLens => self.open_new_lens(),
            TelemetryAction::RequestSignal { proc_info, signal } => {
                match heft_core::action::ProcessTarget::try_from(&proc_info) {
                    Err(error) => self.push_toast(action_text::outcome(&Err(error)), true),
                    Ok(target) => {
                        self.confirm_kill = Some(ConfirmKillModal {
                            host_id: host_id.to_owned(),
                            target,
                            signal,
                            safety: heft_core::safety::evaluate_process_safety(&proc_info),
                        })
                    }
                }
            }
        }
    }

    pub(super) fn collect_change(&mut self, host_id: &HostId, path: String, bytes: u64) {
        if self.change.target_id.is_some()
            || &self.change.live_host_id != host_id
            || self.change.is_computing_diff
            || !self
                .change
                .baseline_snapshot
                .as_ref()
                .is_some_and(|baseline| &baseline.meta.host_id == host_id)
        {
            self.push_toast(tr!(require_live_scan), true);
            return;
        }
        self.add_to_collector(host_id, path, bytes);
    }

    pub(super) fn add_to_collector(&mut self, host_id: &HostId, path: String, bytes: u64) {
        let identity = self
            .hosts
            .get(host_id)
            .and_then(|host| host.scan.live_disk())
            .and_then(|tree| tree.identity_at(&path));
        match self.check_removal(host_id, &path, Some(bytes), identity) {
            Ok(item) => self.stage(item),
            Err(message) => self.push_toast(message, true),
        }
    }

    pub(super) fn check_removal(
        &self,
        host_id: &HostId,
        path: &str,
        bytes: Option<u64>,
        identity: Option<FileIdentity>,
    ) -> Result<CollectorItem, String> {
        if host_id != &HostId::LOCAL {
            return Err(tr!(action_remote_removal_disabled).to_owned());
        }
        let safety = self.path_verdict(host_id, path);
        if let SafetyVerdict::Protected(reason) = safety {
            return Err(action_text::outcome(&Err(
                heft_core::action::ActionError::BlockedPath {
                    path: path.to_owned(),
                    reason,
                },
            )));
        }
        Ok(CollectorItem {
            identity: identity.ok_or(tr!(require_live_scan))?,
            host_id: host_id.clone(),
            path: path.to_owned(),
            bytes,
            safety,
        })
    }

    pub(super) fn path_verdict(&self, host_id: &HostId, path: &str) -> SafetyVerdict {
        let system_owned = (host_id == &HostId::LOCAL)
            .then_some(path)
            .and_then(heft_scanner::system_owned);
        match system_owned {
            Some(reason) => SafetyVerdict::Protected(reason),
            None => self.lenses_for(host_id).path_safety(path),
        }
    }

    pub(super) fn stage(&mut self, item: CollectorItem) {
        let is_staged = self
            .collector
            .iter()
            .any(|staged| staged.host_id == item.host_id && staged.path == item.path);
        if !is_staged {
            self.collector.push(item);
        }
    }

    pub(super) fn render_action_dialogs(&mut self, ctx: &egui::Context, theme: &Theme) {
        self.render_removal_dialog(ctx, theme);
        self.render_signal_dialog(ctx, theme);
        self.render_file_dialog(ctx, theme);
    }

    fn requires_confirmation(&self, selection: &ConfirmDeleteModal) -> bool {
        selection.mode == RemovalMode::Permanent
            || self.settings.confirm_before_trash
            || selection.host_id != HostId::LOCAL
            || selection.items.iter().any(|item| item.safety.is_caution())
    }

    fn refuse_remote_removal(&mut self, host_id: &HostId) -> bool {
        let refused = host_id != &HostId::LOCAL;
        if refused {
            self.push_toast(tr!(action_remote_removal_disabled), true);
        }
        refused
    }

    fn submit_removal(&mut self, selection: ConfirmDeleteModal) {
        if self.refuse_remote_removal(&selection.host_id) {
            return;
        }
        if selection.mode == RemovalMode::Permanent && !self.settings.allow_permanent_delete {
            return;
        }
        let targets = selection
            .items
            .into_iter()
            .map(|item| heft_core::action::FileTarget {
                path: item.path,
                identity: item.identity,
            })
            .collect();
        self.dispatch(
            selection.host_id,
            Action::Remove {
                targets,
                mode: selection.mode,
            },
        );
    }

    pub(super) fn dispatch(&mut self, host_id: HostId, action: Action) {
        let progress = self.start_action(host_id.clone(), action.clone());
        let command = WorkerCommand::Execute {
            approval: AuthorizedAction { host_id, action },
            progress: progress.clone(),
        };
        if self.worker.tx.send(command).is_err() {
            self.end_action(&progress);
            self.push_toast(tr!(action_unconfirmed), true);
        }
    }

    fn render_removal_dialog(&mut self, ctx: &egui::Context, theme: &Theme) {
        if let Some(modal) = self.confirm_delete.take() {
            let mut decision = Decision::Pending;
            let title = if modal.mode == RemovalMode::Permanent {
                tr!(confirm_permanent_delete)
            } else {
                tr!(confirm_move_to_trash)
            };
            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .default_width(460.0)
                .max_width(560.0)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(format!(
                            tr!(item_s_on_fmt),
                            if modal.mode == RemovalMode::Permanent {
                                tr!(permanently_delete)
                            } else {
                                tr!(move_to_trash)
                            },
                            modal.items.len(),
                            modal.host_id,
                            total_size(&modal.items)
                        ))
                        .strong()
                        .color(if modal.mode == RemovalMode::Permanent {
                            theme.danger
                        } else {
                            theme.text
                        }),
                    );
                    ui.label(tr!(allocation_caution));
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .max_height(200.0)
                        .show(ui, |ui| {
                            for item in &modal.items {
                                ui.horizontal(|ui| {
                                    let path = collapse_home(&item.path, &self.lens_cfg.home);
                                    ui.add(egui::Label::new(RichText::new(path).size(12.0)).wrap())
                                        .on_hover_text(&item.path);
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
                        let style = if modal.mode == RemovalMode::Permanent {
                            PillStyle::Danger
                        } else {
                            PillStyle::Primary
                        };
                        if pill_button(
                            ui,
                            ui.scope_id().with("exec_delete_confirm"),
                            if modal.mode == RemovalMode::Permanent {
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
                            decision = Decision::Confirm;
                        }
                        if ui.button(tr!(cancel)).clicked() {
                            decision = Decision::Cancel;
                        }
                    });
                });
            match decision {
                Decision::Confirm => self.submit_removal(modal),
                Decision::Cancel => {}
                Decision::Pending => self.confirm_delete = Some(modal),
            }
        }
    }

    fn render_signal_dialog(&mut self, ctx: &egui::Context, theme: &Theme) {
        if let Some(modal) = self.confirm_kill.take() {
            let mut decision = Decision::Pending;
            egui::Window::new(tr!(confirm_process_signal))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(format!(
                            tr!(send_to_pid_on_fmt),
                            modal.signal.symbol(),
                            modal.target.name,
                            modal.target.pid,
                            modal.host_id
                        ))
                        .strong(),
                    );
                    if let Some(reason) = action_text::safety(&modal.safety) {
                        ui.label(RichText::new(reason).size(11.5).color(theme.warn));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if pill_button(
                            ui,
                            ui.scope_id().with("exec_kill_confirm"),
                            if modal.signal == ProcessSignal::Kill {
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
                            decision = Decision::Confirm;
                        }
                        if ui.button(tr!(cancel)).clicked() {
                            decision = Decision::Cancel;
                        }
                    });
                });
            match decision {
                Decision::Confirm => self.dispatch(
                    modal.host_id,
                    Action::Signal {
                        target: modal.target,
                        signal: modal.signal,
                    },
                ),
                Decision::Cancel => {}
                Decision::Pending => self.confirm_kill = Some(modal),
            }
        }
    }
}

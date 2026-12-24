use super::HeftApp;
use crate::state::{CollectorItem, ConfirmDeleteModal, ConfirmKillModal};
use crate::views::telemetry::TelemetryAction;
use egui::{RichText, Vec2};
use heft_application::WorkerCommand;
use heft_core::HostId;
use heft_core::action::{Action, ActionReport, ProcessSignal, RemovalMode};
use heft_core::format::format_bytes;
use heft_core::safety::evaluate_path_safety;
use heft_ui::{PillStyle, Theme, action_text, badge, pill_button, tr, with_alpha};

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
        if self.requires_confirmation(&selection) {
            self.confirm_delete = Some(selection);
        } else {
            self.submit_removal(selection);
        }
    }

    pub(super) fn finish_action(
        &mut self,
        host_id: HostId,
        outcome: heft_core::action::ActionOutcome,
    ) {
        let message = action_text::outcome(&outcome);
        match outcome {
            Err(_) => self.push_toast(message, true),
            Ok(ActionReport::Signaled { .. }) => {
                self.push_toast(message, false);
                self.request_telemetry(&host_id, self.poll_detail(&host_id));
            }
            Ok(ActionReport::Removal {
                removed, failures, ..
            }) => {
                self.push_toast(message, !failures.is_empty());
                if removed.is_empty() {
                    return;
                }
                let removed: std::collections::HashSet<_> = removed.into_iter().collect();
                self.collector
                    .retain(|item| item.host_id != host_id || !removed.contains(&item.path));
                if let Some(path) = self.host_scan_paths.get(&host_id).cloned() {
                    self.start_scan(&host_id, &path);
                }
            }
        }
    }

    pub(super) fn handle_telemetry_action(&mut self, host_id: &HostId, action: TelemetryAction) {
        match action {
            TelemetryAction::None => {}
            TelemetryAction::PollNow => {
                self.request_telemetry(host_id, super::TelemetryDetail::Full);
            }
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
        if self.refuse_remote_removal(host_id) {
            return;
        }
        let Some(identity) = self
            .hosts
            .get(host_id)
            .and_then(|host| host.scan.live_disk())
            .and_then(|tree| tree.identity_at(&path))
        else {
            self.push_toast(tr!(require_live_scan), true);
            return;
        };
        let home = if host_id == &HostId::LOCAL {
            Some(self.lens_cfg.home.as_str())
        } else {
            None
        };
        let safety = evaluate_path_safety(&path, home);
        if let heft_core::safety::SafetyVerdict::Protected(reason) = safety {
            self.push_toast(
                action_text::outcome(&Err(heft_core::action::ActionError::BlockedPath {
                    path,
                    reason,
                })),
                true,
            );
            return;
        }
        if self
            .collector
            .iter()
            .any(|item| &item.host_id == host_id && item.path == path)
        {
            return;
        }
        self.collector.push(CollectorItem {
            identity,
            host_id: host_id.clone(),
            path,
            bytes,
            safety,
        });
    }

    pub(super) fn render_action_dialogs(&mut self, ctx: &egui::Context, theme: &Theme) {
        self.render_removal_dialog(ctx, theme);
        self.render_signal_dialog(ctx, theme);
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
        let Some(tree) = self
            .hosts
            .get(&selection.host_id)
            .and_then(|host| host.scan.live_disk())
        else {
            self.push_toast(tr!(require_live_scan), true);
            return;
        };
        if selection.items.iter().any(|item| {
            item.host_id != selection.host_id || tree.identity_at(&item.path) != Some(item.identity)
        }) {
            self.push_toast(tr!(require_live_scan), true);
            return;
        }
        let targets = selection
            .items
            .into_iter()
            .map(|item| heft_core::action::RemovalTarget {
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

    fn dispatch(&mut self, host_id: HostId, action: Action) {
        if self
            .worker
            .tx
            .send(WorkerCommand::Execute(AuthorizedAction { host_id, action }))
            .is_err()
        {
            self.push_toast(tr!(action_unconfirmed), true);
        }
    }

    fn render_removal_dialog(&mut self, ctx: &egui::Context, theme: &Theme) {
        if let Some(modal) = self.confirm_delete.take() {
            let mut decision = Decision::Pending;
            let total_bytes: u64 = modal.items.iter().map(|i| i.bytes).sum();
            let title = if modal.mode == RemovalMode::Permanent {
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
                            if modal.mode == RemovalMode::Permanent {
                                tr!(permanently_delete)
                            } else {
                                tr!(move_to_trash)
                            },
                            modal.items.len(),
                            modal.host_id,
                            format_bytes(total_bytes)
                        ))
                        .strong()
                        .color(if modal.mode == RemovalMode::Permanent {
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

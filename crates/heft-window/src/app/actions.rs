use super::HeftApp;
use crate::state::{CollectorItem, ConfirmDeleteModal, ConfirmKillModal};
use crate::views::telemetry::TelemetryAction;
use egui::{RichText, Vec2};
use heft_application::WorkerCommand;
use heft_core::HostId;
use heft_core::action::{Action, ActionReport, ProcessSignal, RemovalMode};
use heft_core::format::{collapse_home, format_bytes};
use heft_core::listing::{Entry, EntryKind};
use heft_core::tree::{DiskTree, FileIdentity, NodeKind};
use heft_lenses::LensEngine;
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

#[derive(Clone, Copy)]
pub(super) struct Shown {
    pub(super) bytes: Option<u64>,
    pub(super) may_be_a_part: bool,
}

impl Shown {
    pub(super) fn whole(bytes: u64) -> Self {
        Self {
            bytes: Some(bytes),
            may_be_a_part: false,
        }
    }

    fn whole_and_hidden(self, scan: Option<&DiskTree>, path: &str) -> (Option<u64>, Option<u64>) {
        let node = scan.and_then(|tree| Some(tree.get(tree.find_by_path(path)?)));
        if node.is_some_and(|node| node.kind != NodeKind::Dir) {
            return (self.bytes, Some(0));
        }
        let scanned = node.map(|node| node.allocated_size);
        match (scanned, self.bytes) {
            (Some(scanned), Some(shown)) => (
                Some(scanned.max(shown)),
                Some(scanned.saturating_sub(shown)),
            ),
            _ if self.may_be_a_part => (scanned, None),
            _ => (scanned.or(self.bytes), Some(0)),
        }
    }
}

pub(super) fn refusal(lenses: &LensEngine, entry: &Entry) -> Option<String> {
    if matches!(entry.kind, EntryKind::Link { .. }) {
        return Some(tr!(cannot_remove_links).to_owned());
    }
    protected_reason(lenses, &entry.path)
}

pub(super) fn protected_reason(lenses: &LensEngine, path: &str) -> Option<String> {
    let reason = heft_scanner::system_owned(path).or_else(|| lenses.protection(path))?;
    let reason = action_text::protection(reason);
    let name = path.rsplit('/').next().unwrap_or(path);
    Some(format!(tr!(refused_item_fmt), name = name, reason = reason))
}

fn must_ask(items: &[CollectorItem], mode: RemovalMode, asks_before_trash: bool) -> bool {
    let needs_a_look = |item: &CollectorItem| {
        item.hidden_bytes != Some(0) || item.safety.is_caution() || item.host_id != HostId::LOCAL
    };
    mode == RemovalMode::Permanent || asks_before_trash || items.iter().any(needs_a_look)
}

enum Decision {
    Pending,
    Confirm,
    Cancel,
}

fn hidden_part(items: &[CollectorItem]) -> Option<String> {
    let hidden: Option<u64> = items.iter().map(|item| item.hidden_bytes).sum();
    match hidden {
        Some(0) => None,
        Some(hidden) => {
            let hidden = format_bytes(hidden);
            Some(format!(tr!(hidden_part_goes_fmt), hidden = hidden))
        }
        None => Some(tr!(unmeasured_part_goes).to_owned()),
    }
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
        let asks = self.settings.confirm_before_trash;
        if must_ask(&selection.items, selection.mode, asks) {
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
            Err(_) => {
                self.undo.cancel();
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
                if removed.is_empty() {
                    return;
                }
                self.collector
                    .retain(|item| item.host_id != host_id || !removed.contains(&item.path));
                self.browse_at(&host_id).refresh_soon();
                let lenses = self.lenses_for(&host_id).clone();
                if let Some(host) = self.hosts.get_mut(&host_id) {
                    host.scan.forget(&removed);
                    host.scan.refresh_audit(&self.worker, lenses.config());
                }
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

    pub(super) fn add_to_collector(&mut self, host_id: &HostId, path: String, shown: Shown) {
        let identity = self
            .hosts
            .get(host_id)
            .and_then(|host| host.scan.live_disk())
            .and_then(|tree| tree.identity_at(&path));
        match self.check_removal(host_id, &path, shown, identity) {
            Ok(item) => self.stage(item),
            Err(message) => self.push_toast(message, true),
        }
    }

    pub(super) fn check_removal(
        &self,
        host_id: &HostId,
        path: &str,
        shown: Shown,
        identity: Option<FileIdentity>,
    ) -> Result<CollectorItem, String> {
        if host_id != &HostId::LOCAL {
            return Err(tr!(action_remote_removal_disabled).to_owned());
        }
        let lenses = self.lenses_for(host_id);
        if let Some(reason) = protected_reason(lenses, path) {
            return Err(reason);
        }
        let settled = self
            .hosts
            .get(host_id)
            .and_then(|h| h.scan.settled_tree())
            .map(AsRef::as_ref);
        let (bytes, hidden_bytes) = shown.whole_and_hidden(settled, path);
        Ok(CollectorItem {
            identity: identity.ok_or(tr!(require_live_scan))?,
            host_id: host_id.clone(),
            path: path.to_owned(),
            bytes,
            hidden_bytes,
            safety: lenses.path_safety(path),
        })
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
                    if let Some(text) = hidden_part(&modal.items) {
                        let text = RichText::new(text).size(12.5).color(theme.warn);
                        ui.add(egui::Label::new(text).wrap());
                    }
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .max_height(200.0)
                        .show(ui, |ui| {
                            for item in &modal.items {
                                ui.horizontal(|ui| {
                                    let path = collapse_home(&item.path, &self.lens_cfg.home);
                                    ui.add(egui::Label::new(RichText::new(path).size(12.0)).wrap())
                                        .on_hover_text(&item.path);
                                    if let (Some(whole), Some(hidden @ 1..)) =
                                        (item.bytes, item.hidden_bytes)
                                    {
                                        let text = format!(
                                            tr!(item_with_hidden_fmt),
                                            bytes = format_bytes(whole),
                                            hidden = format_bytes(hidden)
                                        );
                                        ui.label(
                                            RichText::new(text).size(12.0).color(theme.text_dim),
                                        );
                                    }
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
                            match modal.signal {
                                ProcessSignal::Kill => tr!(force_kill),
                                ProcessSignal::Terminate => tr!(terminate),
                                other => other.symbol(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use heft_core::safety::SafetyVerdict;
    use heft_core::tree::EntryStats;

    #[test]
    fn a_view_that_may_hide_part_of_a_folder_always_asks_and_counts_the_whole() {
        let mut tree = DiskTree::new("/home/example");
        let size = EntryStats {
            logical_size: 33,
            allocated_size: 33,
            file_count: 1,
            mtime: 0,
        };
        tree.add_child(tree.root, ".cache".into(), NodeKind::Dir, size);
        let asks = |name: &str, bytes, may_be_a_part| {
            let shown = Shown {
                bytes,
                may_be_a_part,
            };
            let path = format!("/home/example/{name}");
            let (bytes, hidden_bytes) = shown.whole_and_hidden(Some(&tree), &path);
            let item = CollectorItem {
                identity: "1-2-3".parse().unwrap(),
                host_id: HostId::LOCAL,
                path,
                bytes,
                hidden_bytes,
                safety: SafetyVerdict::Safe,
            };
            (bytes, must_ask(&[item], RemovalMode::Trash, false))
        };
        assert_eq!(asks(".cache", Some(16), true), (Some(33), true));
        assert_eq!(asks(".cache", Some(33), true), (Some(33), false));
        assert_eq!(asks("new", None, true), (None, true));
        assert_eq!(asks("new", None, false), (None, false));
    }
}

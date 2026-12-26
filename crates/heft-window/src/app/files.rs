use super::HeftApp;
use crate::browse::{BrowseSource, BrowseState, parent_of};
use crate::views::path_menu::PathCommand;
use egui::{Context, RichText, Ui};
use heft_application::{BrowseItem, BrowseReply, BrowseRow, RowSource, WorkerCommand};
use heft_core::HostId;
use heft_core::action::{
    Action, ActionError, ActionProgress, FileTarget, Placement, PlacementChange, TransferMode,
};
use heft_core::format::{collapse_home, expand_home, format_bytes};
use heft_core::listing::ListError;
use heft_core::safety::{Caution, SafetyVerdict, is_file_name};
use heft_lenses::LensRoute;
use heft_ui::{Theme, action_text, tr};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DIALOG_WIDTH: f32 = 520.0;
const SHOW_PROGRESS_AFTER: Duration = Duration::from_millis(400);
const WAIT_ON_EXIT: Duration = Duration::from_secs(5);

pub(super) enum Dialog {
    Name(NameDialog),
    Destination(Box<DestinationDialog>),
}

pub(super) struct NameDialog {
    host: HostId,
    purpose: NamePurpose,
    name: String,
    taken: Vec<String>,
    just_opened: bool,
}

enum NamePurpose {
    Rename(FileTarget),
    NewFolder(String),
}

pub(super) struct DestinationDialog {
    host: HostId,
    mode: TransferMode,
    targets: Vec<FileTarget>,
    shared: bool,
    picker: BrowseState,
    address: String,
    shortcuts: Vec<(String, String)>,
}

pub(super) struct RunningAction {
    host: HostId,
    action: Action,
    progress: Arc<ActionProgress>,
    started: Instant,
}

impl RunningAction {
    pub(super) fn is_restore(&self) -> bool {
        matches!(self.action, Action::Restore { .. })
    }
}

pub(super) fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn describe(targets: &[FileTarget]) -> String {
    match targets {
        [one] => name_of(&one.path).to_owned(),
        _ => format!(tr!(items_count_fmt), count = targets.len()),
    }
}

impl NameDialog {
    fn problem(&self) -> Option<&'static str> {
        let current = match &self.purpose {
            NamePurpose::Rename(target) => name_of(&target.path),
            NamePurpose::NewFolder(_) => "",
        };
        if self.name.is_empty() || self.name == current {
            Some("")
        } else if !is_file_name(&self.name) {
            Some(tr!(name_invalid))
        } else if self.taken.contains(&self.name) {
            Some(tr!(name_taken))
        } else {
            None
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, theme: &Theme) -> Option<bool> {
        let mut answer = None;
        let (title, confirm) = match &self.purpose {
            NamePurpose::Rename(_) => (tr!(rename_confirm), tr!(rename_confirm)),
            NamePurpose::NewFolder(_) => (tr!(new_folder_title), tr!(new_folder_confirm)),
        };
        let shown = egui::Modal::new(egui::Id::unique("name_dialog")).show(ctx, |ui| {
            ui.set_width(DIALOG_WIDTH * 0.75);
            ui.heading(title);
            ui.small(match &self.purpose {
                NamePurpose::Rename(target) => &target.path,
                NamePurpose::NewFolder(folder) => folder,
            });
            ui.add_space(6.0);
            let field = egui::TextEdit::singleline(&mut self.name)
                .hint_text(tr!(name))
                .desired_width(f32::INFINITY);
            let mut field = field.show(ui);
            if std::mem::take(&mut self.just_opened) {
                field.response.request_focus();
                let stem = match self.name.rfind('.') {
                    None | Some(0) => self.name.as_str(),
                    Some(dot) => &self.name[..dot],
                };
                let end = egui::text::CCursor::new(stem.chars().count());
                let range = egui::text::CCursorRange::two(egui::text::CCursor::new(0), end);
                field.state.cursor.set_char_range(Some(range));
                field.state.store(ctx, field.response.id);
            }
            let submitted =
                field.response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let problem = self.problem();
            ui.label(RichText::new(problem.unwrap_or("")).color(theme.warn));
            ui.horizontal(|ui| {
                let button = ui.add_enabled(problem.is_none(), egui::Button::new(confirm));
                if button.clicked() || (submitted && problem.is_none()) {
                    answer = Some(true);
                } else if submitted {
                    field.response.request_focus();
                }
                if ui.button(tr!(cancel)).clicked() {
                    answer = Some(false);
                }
            });
        });
        answer.or(shown.should_close().then_some(false))
    }

    fn into_action(self) -> (HostId, Action) {
        let name = self.name;
        let action = match self.purpose {
            NamePurpose::Rename(target) => Action::Rename { target, name },
            NamePurpose::NewFolder(folder) => Action::CreateFolder { folder, name },
        };
        (self.host, action)
    }
}

impl DestinationDialog {
    fn open(&mut self, folder: &str) {
        self.picker.open_folder(&LensRoute::default(), folder);
        self.address = folder.to_owned();
    }

    fn is_listed(&self) -> bool {
        self.picker.is_answered() && self.picker.error().is_none()
    }

    fn clashes(&self) -> usize {
        let is_taken = |target: &&FileTarget| {
            let mut rows = self.picker.all_rows();
            rows.any(|row| row.name() == name_of(&target.path))
        };
        self.targets.iter().filter(is_taken).count()
    }

    fn problem(&self) -> Option<&'static str> {
        let folder = &self.picker.folder;
        let is_here = |target: &FileTarget| parent_of(&target.path) == Some(folder);
        let is_inside = |target: &FileTarget| {
            let rest = folder.strip_prefix(&target.path);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        if self.targets.iter().all(is_here) {
            Some(tr!(destination_same))
        } else if self.targets.iter().any(is_inside) {
            Some(tr!(placement_inside_itself))
        } else if self.clashes() == self.targets.len() {
            Some(tr!(destination_all_taken))
        } else {
            None
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, home: &str, theme: &Theme) -> Option<bool> {
        if self.picker.is_answered() && self.picker.address.is_none() {
            self.address.clone_from(&self.picker.folder);
        }
        let mut answer = None;
        let mut next = None;
        let (title, confirm) = match self.mode {
            TransferMode::Copy => (tr!(copy_items_to_fmt), tr!(copy_here)),
            TransferMode::Move => (tr!(move_items_to_fmt), tr!(move_here)),
        };
        let shown = egui::Modal::new(egui::Id::unique("destination_dialog")).show(ctx, |ui| {
            ui.set_width(DIALOG_WIDTH);
            let title = title.replace("{what}", &describe(&self.targets));
            ui.add(egui::Label::new(RichText::new(title).heading()).truncate());
            if self.shared && self.mode == TransferMode::Move {
                ui.label(RichText::new(tr!(safety_shared_software)).color(theme.warn));
            }
            ui.horizontal_wrapped(|ui| {
                for (label, path) in &self.shortcuts {
                    if ui.small_button(label).on_hover_text(path).clicked() {
                        next = Some(path.clone());
                    }
                }
            });
            ui.horizontal(|ui| {
                let above = parent_of(&self.picker.folder);
                let up = ui.add_enabled(above.is_some(), egui::Button::new("▲"));
                if up.on_hover_text(tr!(up_folder)).clicked() {
                    next = above.map(str::to_owned);
                }
                let field = egui::TextEdit::singleline(&mut self.address)
                    .hint_text(tr!(path_to_open))
                    .desired_width(f32::INFINITY);
                let field = ui.add(field);
                self.picker.address = field.has_focus().then(|| self.address.clone());
                if field.lost_focus() && next.is_none() {
                    next = Some(expand_home(self.address.trim(), home));
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.4)
                .min_scrolled_height(180.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(folder) = self.folder_list(ui, theme) {
                        next = Some(folder);
                    }
                });
            ui.separator();
            let problem = if self.is_listed() {
                self.problem()
            } else {
                None
            };
            let clashes = self.clashes();
            let note = match problem {
                Some(problem) => problem.to_owned(),
                None if clashes > 0 => format!(tr!(destination_some_taken_fmt), count = clashes),
                None => String::new(),
            };
            ui.label(RichText::new(note).color(theme.warn));
            ui.horizontal(|ui| {
                let is_ready = self.is_listed()
                    && problem.is_none()
                    && self.address == self.picker.folder
                    && next.is_none();
                if ui
                    .add_enabled(is_ready, egui::Button::new(confirm))
                    .on_hover_text(&self.picker.folder)
                    .clicked()
                {
                    answer = Some(true);
                }
                if ui.button(tr!(cancel)).clicked() {
                    answer = Some(false);
                }
            });
        });
        if let Some(folder) = next.filter(|folder| !folder.is_empty()) {
            self.open(&folder);
        }
        answer.or(shown.should_close().then_some(false))
    }

    fn folder_list(&self, ui: &mut Ui, theme: &Theme) -> Option<String> {
        if let Some(error) = self.picker.error() {
            ui.label(RichText::new(crate::views::browse::list_error(error)).color(theme.warn));
            return None;
        }
        let folders = self
            .picker
            .shown()
            .filter_map(BrowseRow::item)
            .filter(|item| item.entry.leads_to_folder() && !item.entry.is_app());
        let mut opened = None;
        let mut is_empty = true;
        for item in folders {
            is_empty = false;
            let label = egui::Button::new(&item.entry.name).frame(false).truncate();
            if ui.add(label).on_hover_text(&item.entry.path).clicked() {
                opened = Some(item.entry.path.clone());
            }
        }
        if is_empty {
            let text = if self.picker.is_answered() {
                tr!(destination_no_folders)
            } else {
                tr!(reading_folder)
            };
            ui.label(RichText::new(text).color(theme.text_faint));
        }
        opened
    }
}

impl HeftApp {
    pub(super) fn run_file_command(&mut self, host: &HostId, command: &PathCommand) {
        let mode = match command {
            PathCommand::NewFolder => {
                let Some(browse) = self.browse.get(host) else {
                    return;
                };
                self.file_dialog = Some(Dialog::Name(NameDialog {
                    host: host.clone(),
                    purpose: NamePurpose::NewFolder(browse.folder.clone()),
                    name: String::new(),
                    taken: self.names_beside(host),
                    just_opened: true,
                }));
                return;
            }
            PathCommand::Rename => None,
            PathCommand::CopyTo => Some(TransferMode::Copy),
            PathCommand::MoveTo => Some(TransferMode::Move),
            _ => return,
        };
        let changes_original = mode != Some(TransferMode::Copy);
        match self.selected_targets(host, changes_original) {
            Err(message) => self.push_toast(message, true),
            Ok((targets, shared)) => match mode {
                Some(mode) => self.choose_destination(host, targets, mode, shared),
                None => {
                    if let Ok([target]) = <[_; 1]>::try_from(targets) {
                        self.file_dialog = Some(Dialog::Name(NameDialog {
                            host: host.clone(),
                            name: name_of(&target.path).to_owned(),
                            taken: self.names_beside(host),
                            purpose: NamePurpose::Rename(target),
                            just_opened: true,
                        }));
                    }
                }
            },
        }
    }

    fn names_beside(&self, host: &HostId) -> Vec<String> {
        let Some(browse) = self.browse.get(host).filter(|browse| !browse.gather) else {
            return Vec::new();
        };
        browse.all_rows().map(|row| row.name().to_owned()).collect()
    }

    fn selected_targets(
        &self,
        host: &HostId,
        changes_original: bool,
    ) -> Result<(Vec<FileTarget>, bool), String> {
        let refused = |error| Err(action_text::outcome(&Err(error)));
        let browse = self.browse.get(host);
        let items: Vec<&BrowseItem> = browse
            .filter(|browse| browse.source() == RowSource::Live)
            .into_iter()
            .flat_map(BrowseState::selection)
            .filter_map(BrowseRow::item)
            .collect();
        if items.is_empty() {
            return refused(ActionError::EmptySelection);
        }
        let mut shared = false;
        let mut targets = Vec::new();
        for item in items {
            let path = item.entry.path.clone();
            if changes_original {
                match self.path_verdict(host, &path) {
                    SafetyVerdict::Protected(reason) => {
                        return refused(ActionError::BlockedPath { path, reason });
                    }
                    verdict => shared |= verdict == SafetyVerdict::Caution(Caution::SharedSoftware),
                }
            }
            let Some(identity) = item.entry.identity else {
                return Err(if host == &HostId::LOCAL {
                    tr!(placement_special_file).to_owned()
                } else {
                    tr!(identity_needs_agent).to_owned()
                });
            };
            targets.push(FileTarget { path, identity });
        }
        Ok((targets, shared))
    }

    fn choose_destination(
        &mut self,
        host: &HostId,
        targets: Vec<FileTarget>,
        mode: TransferMode,
        shared: bool,
    ) {
        let folder = self.browsed_folder(host);
        let mut picker = BrowseState::new(folder.clone());
        picker.sort = (crate::browse::BrowseColumn::Name, false);
        if let Some(browse) = self.browse.get(host) {
            picker.show_hidden = browse.show_hidden;
        }
        let defaults = self.places(host);
        let chosen = self.settings.places.get(host);
        let shows_volumes = chosen.is_none_or(|places| !places.hide_volumes);
        let places = match chosen {
            Some(places) => places.visible(&defaults),
            None => defaults,
        };
        let mut shortcuts: Vec<(String, String)> = places
            .into_iter()
            .map(|place| (place.label, place.path))
            .collect();
        let sample = self
            .hosts
            .get(host)
            .and_then(|host| host.telemetry_history.latest())
            .filter(|_| shows_volumes);
        for volume in sample.map_or(&[][..], |sample| sample.volumes.as_slice()) {
            let path = &volume.mount_point;
            if !shortcuts.iter().any(|(_, known)| known == path) {
                let name = name_of(path);
                let label = if name.is_empty() { path.as_str() } else { name };
                shortcuts.push((label.to_owned(), path.clone()));
            }
        }
        self.file_dialog = Some(Dialog::Destination(Box::new(DestinationDialog {
            host: host.clone(),
            mode,
            targets,
            shared,
            picker,
            address: folder,
            shortcuts,
        })));
    }

    pub(super) fn poll_destination(&mut self, ctx: &Context) {
        let Some(Dialog::Destination(dialog)) = &mut self.file_dialog else {
            return;
        };
        let Some(host) = self.hosts.get(&dialog.host) else {
            return;
        };
        let evidence = BrowseSource {
            sizes: None,
            is_saved: false,
            lenses: host.lenses.as_ref().unwrap_or(&self.engine),
            knows_home: !host.profile.is_remote() || host.lenses.is_some(),
        };
        let route = LensRoute::default();
        if let Some(request) = dialog.picker.next_request(&dialog.host, &route, &evidence) {
            let _ = self.worker.tx.send(WorkerCommand::Browse(request));
        }
        if let Some(wait) = dialog.picker.next_refresh() {
            ctx.request_repaint_after(wait);
        }
    }

    pub(super) fn receive_destination(
        &mut self,
        host: &HostId,
        ticket: u64,
        reply: Result<BrowseReply, ListError>,
    ) -> Option<Result<BrowseReply, ListError>> {
        match &mut self.file_dialog {
            Some(Dialog::Destination(dialog))
                if &dialog.host == host && dialog.picker.awaits(ticket) =>
            {
                dialog.picker.receive(ticket, reply);
                None
            }
            _ => Some(reply),
        }
    }

    pub(super) fn render_file_dialog(&mut self, ctx: &Context, theme: &Theme) {
        let Some(mut dialog) = self.file_dialog.take() else {
            return;
        };
        let answer = match &mut dialog {
            Dialog::Name(dialog) => dialog.show(ctx, theme),
            Dialog::Destination(dialog) => {
                let home = self.lenses_for(&dialog.host).config().home.clone();
                dialog.show(ctx, &home, theme)
            }
        };
        match (answer, dialog) {
            (None, dialog) => self.file_dialog = Some(dialog),
            (Some(false), _) => {}
            (Some(true), Dialog::Name(dialog)) => {
                let (host, action) = dialog.into_action();
                self.dispatch(host, action);
            }
            (Some(true), Dialog::Destination(dialog)) => {
                let action = Action::Transfer {
                    folder: dialog.picker.folder.clone(),
                    targets: dialog.targets,
                    mode: dialog.mode,
                };
                self.dispatch(dialog.host, action);
            }
        }
    }

    pub(super) fn start_action(&mut self, host: HostId, action: Action) -> Arc<ActionProgress> {
        let progress = Arc::new(ActionProgress::new());
        self.running_actions.push(RunningAction {
            host,
            action,
            progress: progress.clone(),
            started: Instant::now(),
        });
        progress
    }

    pub(super) fn end_action(&mut self, progress: &Arc<ActionProgress>) -> Option<RunningAction> {
        let mut running = self.running_actions.iter();
        let index = running.position(|running| Arc::ptr_eq(&running.progress, progress))?;
        Some(self.running_actions.remove(index))
    }

    pub(super) fn show_placed(
        &mut self,
        host: &HostId,
        change: PlacementChange,
        placed: &[Placement],
    ) {
        if placed.is_empty() {
            return;
        }
        let kept = |path: &str| {
            let left = placed.iter().filter(|_| change != PlacementChange::Copied);
            let mut gone = left.filter_map(|item| item.from.as_deref());
            !gone.any(|from| std::path::Path::new(path).starts_with(from))
        };
        self.collector
            .retain(|item| &item.host_id != host || kept(&item.path));
        let lenses = self.lenses_for(host).clone();
        if let Some(host) = self.hosts.get_mut(host) {
            if let Some(dupes) = &mut host.dupes {
                dupes
                    .groups
                    .retain(|group| group.paths.iter().all(|path| kept(path)));
                dupes.total_wasted_bytes = dupes.groups.iter().map(|g| g.wasted_bytes).sum();
            }
            host.scan.settle(change, placed);
            host.scan.refresh_audit(&self.worker, lenses.config());
        }
        self.live_scan_seq = self.live_scan_seq.wrapping_add(1);
        self.change.last_diff_pair = None;
        self.refresh_open_changes();
        let browse = self.browse_at(host);
        let here = placed
            .iter()
            .filter(|item| parent_of(&item.to) == Some(browse.folder.as_str()));
        let here: Vec<String> = here.map(|item| item.to.clone()).collect();
        if let Some(first) = here.first() {
            browse.select_only(first);
            browse.selected.extend(here);
        }
    }

    pub(super) fn has_visible_progress(&self) -> bool {
        self.running_actions.iter().any(is_visible)
    }

    pub(super) fn render_running_actions(&self, ui: &mut Ui, theme: &Theme) {
        for running in self
            .running_actions
            .iter()
            .filter(|running| is_visible(running))
        {
            let home = &self.lenses_for(&running.host).config().home;
            let label = self
                .hosts
                .get(&running.host)
                .map(|h| h.profile.label.as_str());
            render_progress(ui, running, home, label.unwrap_or_default(), theme);
        }
    }

    pub(super) fn stop_running_actions(&mut self) {
        for running in &self.running_actions {
            running.progress.cancel();
        }
        let until = Instant::now() + WAIT_ON_EXIT;
        while !self.running_actions.is_empty() {
            let left = until.saturating_duration_since(Instant::now());
            let Ok(event) = self.worker.rx.recv_timeout(left) else {
                return;
            };
            if let heft_application::WorkerEvent::ActionComplete { progress, .. } = event {
                self.end_action(&progress);
            }
        }
    }
}

fn is_visible(running: &RunningAction) -> bool {
    matches!(running.action, Action::Transfer { .. })
        && running.started.elapsed() >= SHOW_PROGRESS_AFTER
}

fn render_progress(ui: &mut Ui, running: &RunningAction, home: &str, host: &str, theme: &Theme) {
    let Action::Transfer {
        targets,
        folder,
        mode,
    } = &running.action
    else {
        return;
    };
    let amount = running.progress.amount();
    let is_cancelled = running.progress.is_cancelled();
    egui::Frame::new()
        .fill(theme.surface)
        .stroke(egui::Stroke::new(1.2_f32, theme.accent))
        .corner_radius(heft_ui::cr(8.0))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(DIALOG_WIDTH * 0.8);
            let folder = collapse_home(folder, home);
            let title = match mode {
                _ if is_cancelled => tr!(cancelling_copy).to_owned(),
                TransferMode::Copy => {
                    format!(
                        tr!(copying_items_fmt),
                        what = describe(targets),
                        folder = folder,
                        host = host
                    )
                }
                TransferMode::Move => {
                    format!(
                        tr!(moving_items_fmt),
                        what = describe(targets),
                        folder = folder,
                        host = host
                    )
                }
            };
            ui.add(egui::Label::new(RichText::new(title).size(12.5).color(theme.text)).truncate());
            ui.horizontal(|ui| {
                let share = amount.bytes as f32 / amount.total_bytes.max(1) as f32;
                let bar = egui::ProgressBar::new(share.min(1.0))
                    .desired_width(ui.available_width() - 80.0)
                    .desired_height(10.0);
                ui.add(bar);
                let cancel = egui::Button::new(tr!(cancel));
                if ui.add_enabled(!is_cancelled, cancel).clicked() {
                    running.progress.cancel();
                }
            });
            let note = format!(
                tr!(copied_amount_fmt),
                bytes = format_bytes(amount.bytes),
                total_bytes = format_bytes(amount.total_bytes),
                files = amount.files,
                total_files = amount.total_files
            );
            ui.label(RichText::new(note).size(11.5).color(theme.text_dim));
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Key, Pos2, Rect};
    use heft_core::listing::{Entry, EntryKind};
    use heft_core::tree::VirtualTree;
    use heft_lenses::{LensEngine, starter_config};

    fn target(path: &str) -> FileTarget {
        FileTarget {
            path: path.into(),
            identity: "1-2-3".parse().unwrap(),
        }
    }

    fn frame(
        ctx: &Context,
        events: Vec<Event>,
        mut show: impl FnMut(&Context) -> Option<bool>,
    ) -> (Option<bool>, Vec<(String, Rect)>) {
        let mut answer = None;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(920.0, 620.0))),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |_| answer = answer.or(show(ctx)));
        output.textures_delta.clear();
        let texts = output.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => {
                let rect = text.galley.rect.translate(text.pos.to_vec2());
                Some((text.galley.text().to_owned(), rect))
            }
            _ => None,
        });
        (answer, texts.collect())
    }

    fn click(texts: &[(String, Rect)], label: &str) -> Vec<Event> {
        let (_, rect) = texts.iter().rfind(|(text, _)| text == label).expect(label);
        let button = |pressed| Event::PointerButton {
            pos: rect.center(),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        vec![
            Event::PointerMoved(rect.center()),
            button(true),
            button(false),
        ]
    }

    fn press(key: Key) -> Vec<Event> {
        vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]
    }

    #[test]
    fn renaming_keeps_the_extension_and_refuses_a_taken_name() {
        let ctx = Context::default();
        let theme = heft_ui::theme_for(Default::default());
        let mut dialog = NameDialog {
            host: HostId::LOCAL,
            purpose: NamePurpose::Rename(target("/work/draft.txt")),
            name: "draft.txt".into(),
            taken: vec!["draft.txt".into(), "final.txt".into()],
            just_opened: true,
        };
        let mut step = |events| frame(&ctx, events, |ctx| dialog.show(ctx, &theme));
        step(vec![]);
        step(vec![]);
        let (answer, _) = step(press(Key::Enter));
        assert_eq!(answer, None);
        step(vec![]);
        step(vec![Event::Text("final".into())]);
        let (_, texts) = step(vec![]);
        assert!(
            texts.iter().any(|(text, _)| text == tr!(name_taken)),
            "{texts:?}"
        );
        assert_eq!(step(press(Key::Enter)).0, None);
        step(vec![]);
        step(vec![Event::Text("2".into())]);
        assert_eq!(step(press(Key::Enter)).0, Some(true));
        let (_, action) = dialog.into_action();
        assert!(matches!(action, Action::Rename { name, .. } if name == "final2.txt"));
    }

    #[test]
    fn a_destination_is_offered_only_once_it_is_listed_and_can_take_the_items() {
        let ctx = Context::default();
        let theme = heft_ui::theme_for(Default::default());
        let lenses = Arc::new(LensEngine::new(starter_config("/work")).unwrap());
        let mut dialog = DestinationDialog {
            host: HostId::LOCAL,
            mode: TransferMode::Move,
            targets: vec![target("/work/album"), target("/work/note")],
            shared: false,
            picker: BrowseState::new("/work".into()),
            address: "/work".into(),
            shortcuts: vec![("Disk".into(), "/disk".into())],
        };
        let list = |dialog: &mut DestinationDialog, names: &[&str]| {
            let evidence = BrowseSource {
                sizes: None,
                is_saved: false,
                lenses: &lenses,
                knows_home: true,
            };
            let picker = &mut dialog.picker;
            let request = picker.next_request(&HostId::LOCAL, &LensRoute::default(), &evidence);
            let request = request.unwrap();
            let folder = request.place.folder.clone();
            let row = |name: &&str| {
                BrowseRow::Item(BrowseItem {
                    entry: Entry {
                        path: format!("{folder}/{name}"),
                        name: (*name).to_owned(),
                        kind: EntryKind::Folder,
                        bytes: 0,
                        modified: 0,
                        created: None,
                        accessed: None,
                        identity: None,
                    },
                    bytes: None,
                    marks: Default::default(),
                })
            };
            let rows = names.iter().map(row).collect();
            let chart = VirtualTree::clone(picker.chart().0);
            assert!(picker.awaits(request.ticket));
            picker.receive(
                request.ticket,
                Ok(BrowseReply {
                    folder: folder.clone(),
                    source: RowSource::Live,
                    matched_bytes: None,
                    rows,
                    chart,
                }),
            );
        };
        let show = |dialog: &mut DestinationDialog, events| {
            frame(&ctx, events, |ctx| dialog.show(ctx, "/work", &theme))
        };
        let says = |texts: &[(String, Rect)], wanted: &str| {
            assert!(
                texts.iter().any(|(text, _)| text == wanted),
                "{wanted}: {texts:?}"
            );
        };
        list(&mut dialog, &["album", "other"]);
        show(&mut dialog, vec![]);
        let (_, texts) = show(&mut dialog, vec![]);
        says(&texts, tr!(destination_same));
        assert_eq!(show(&mut dialog, click(&texts, tr!(move_here))).0, None);

        show(&mut dialog, click(&texts, "album"));
        assert_eq!(dialog.picker.folder, "/work/album");
        list(&mut dialog, &[]);
        let (_, texts) = show(&mut dialog, vec![]);
        says(&texts, tr!(placement_inside_itself));

        show(&mut dialog, click(&texts, "Disk"));
        let (_, texts) = show(&mut dialog, vec![]);
        assert_eq!(show(&mut dialog, click(&texts, tr!(move_here))).0, None);
        list(&mut dialog, &["album"]);
        show(&mut dialog, vec![]);
        let (_, texts) = show(&mut dialog, vec![]);
        says(&texts, &format!(tr!(destination_some_taken_fmt), count = 1));
        assert_eq!(
            show(&mut dialog, click(&texts, tr!(move_here))).0,
            Some(true)
        );
    }
}

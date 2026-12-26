use super::HeftApp;
use crate::browse::{BrowseSource, BrowseState};
use crate::state::{CollectorItem, ConfirmDeleteModal, PaneState, ResourcePage, ResourceTab};
use crate::views::browse::{BrowseAction, BrowseView, FolderPlace, render_browse};
use crate::views::lens_bar::LensBarAction;
use crate::views::mark_editor::{EditorStage, MarkEdit, MarkEditor};
use crate::views::path_menu::{PathCommand, PathMenu};
use eframe::egui;
use egui::{Layout, PopupAnchor, PopupKind, SetOpenCommand};
use heft_application::{BrowseReply, WorkerCommand};
use heft_core::HostId;
use heft_core::Resource;
use heft_core::action::RemovalMode;
use heft_core::format::{collapse_home, expand_home};
use heft_core::listing::{EntryKind, ListError};
use heft_lenses::{LensEngine, LensRoute};
use heft_ui::{Theme, tr};
use std::sync::Arc;

pub(super) struct PathPopup {
    host: HostId,
    path: String,
    bytes: u64,
    just_opened: bool,
}

fn show_popup<R>(
    ctx: &egui::Context,
    name: &str,
    opened: bool,
    kind: PopupKind,
    anchor: Option<egui::Pos2>,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    egui::Popup::new(
        egui::Id::unique(name),
        ctx.clone(),
        anchor.map_or(PopupAnchor::PointerFixed, PopupAnchor::Position),
        egui::LayerId::background(),
    )
    .kind(kind)
    .close_behavior(if kind == PopupKind::Popup {
        egui::PopupCloseBehavior::CloseOnClickOutside
    } else {
        egui::PopupCloseBehavior::CloseOnClick
    })
    .layout(Layout::top_down_justified(egui::Align::Min))
    .style(egui::containers::menu::menu_style)
    .open_memory(opened.then_some(SetOpenCommand::Bool(true)))
    .show(add)
    .map(|shown| shown.inner)
}

impl HeftApp {
    pub(super) fn browse_visible(&self) -> bool {
        self.pane.resource_tab == ResourceTab::Disk
            && self.pane.page(Resource::Disk) == ResourcePage::Live
    }

    pub(super) fn lenses_for(&self, host_id: &HostId) -> &Arc<LensEngine> {
        let own = self.hosts.get(host_id).and_then(|h| h.lenses.as_ref());
        own.unwrap_or(&self.engine)
    }

    pub(super) fn browse_start(&self, host_id: &HostId) -> String {
        if host_id == &HostId::LOCAL {
            let chosen = self.settings.default_scan_path.trim();
            let chosen = if chosen.is_empty() { "~" } else { chosen };
            return expand_home(chosen, &self.lens_cfg.home);
        }
        let host = self.hosts.get(host_id);
        host.map_or("~".into(), |host| host.profile.default_scan_path())
    }

    pub(super) fn browse_at(&mut self, host_id: &HostId) -> &mut BrowseState {
        let start = self.browse_start(host_id);
        self.browse
            .entry(host_id.clone())
            .or_insert_with(|| BrowseState::new(start))
    }

    pub(super) fn browsed_folder(&self, host_id: &HostId) -> String {
        let browse = self.browse.get(host_id);
        browse.map_or_else(|| self.browse_start(host_id), |b| b.folder.clone())
    }

    pub(super) fn poll_browse(&mut self, ctx: &egui::Context) {
        if !self.browse_visible() {
            return;
        }
        let host_id = self.pane.host_id.clone();
        let columns = self.lens_columns(Resource::Disk);
        self.browse_at(&host_id).show_columns(columns);
        let Some(host) = self.hosts.get(&host_id) else {
            return;
        };
        let evidence = BrowseSource {
            sizes: host.scan.settled_tree(),
            is_saved: host.viewed_snapshot().is_some(),
            lenses: host.lenses.as_ref().unwrap_or(&self.engine),
            knows_home: !host.profile.is_remote() || host.lenses.is_some(),
        };
        let Some(browse) = self.browse.get_mut(&host_id) else {
            return;
        };
        if let Some(request) = browse.next_request(&host_id, &self.pane.route, &evidence) {
            let _ = self.worker.tx.send(WorkerCommand::Browse(request));
        }
        if let Some(wait) = browse.next_refresh() {
            ctx.request_repaint_after(wait);
        }
    }

    pub(super) fn receive_browse(
        &mut self,
        host_id: &HostId,
        ticket: u64,
        home: Option<String>,
        reply: Result<BrowseReply, ListError>,
    ) {
        if let Some(reply) = self.receive_destination(host_id, ticket, reply)
            && let Some(browse) = self.browse.get_mut(host_id)
        {
            browse.receive(ticket, reply);
        }
        if let Some(home) = home {
            self.learn_home(host_id, &home);
        }
    }

    fn learn_home(&mut self, host_id: &HostId, home: &str) {
        let Ok(lenses) = self.engine.at_home(home) else {
            return;
        };
        if let Some(host) = self.hosts.get_mut(host_id) {
            host.scan.refresh_audit(&self.worker, lenses.config());
            host.lenses = Some(Arc::new(lenses));
            self.places = None;
        }
    }

    pub(super) fn lens_columns(&self, resource: Resource) -> Vec<String> {
        let hidden = &self.settings.hidden_lens_columns;
        self.lens_cfg
            .dimensions_for(resource)
            .map(|dim| dim.dimension.clone())
            .filter(|name| !hidden.contains(name))
            .collect()
    }

    pub(super) fn hide_column(&mut self, dimension: String, hidden: bool) {
        if hidden {
            self.settings.hidden_lens_columns.insert(dimension);
        } else {
            self.settings.hidden_lens_columns.remove(&dimension);
        }
        self.persist_settings();
    }

    pub(super) fn open_new_lens(&mut self) {
        self.new_dim_modal = crate::state::NewDimensionModal {
            open: true,
            name: String::new(),
            question: String::new(),
        };
    }

    pub(super) fn show_in_browse(&mut self, host_id: &HostId, path: &str) {
        self.pane.open(Resource::Disk, ResourcePage::Live);
        let mut route = std::mem::take(&mut self.pane.route);
        self.browse_at(host_id).show(&mut route, path);
        self.pane.route = route;
    }

    pub(super) fn places(&self, host_id: &HostId) -> Vec<FolderPlace> {
        let lenses = self.lenses_for(host_id).config();
        let home = &lenses.home;
        let is_local = host_id == &HostId::LOCAL;
        let is_known = is_local || self.hosts.get(host_id).is_some_and(|h| h.lenses.is_some());
        let place = |path: String| {
            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
            FolderPlace { path, label: name }
        };
        let mut places = Vec::new();
        if is_known {
            places.push(FolderPlace {
                path: home.clone(),
                label: tr!(home_folder).to_owned(),
            });
        }
        if is_local {
            let standard = [
                dirs::desktop_dir(),
                dirs::document_dir(),
                dirs::download_dir(),
                dirs::picture_dir(),
                dirs::audio_dir(),
                dirs::video_dir(),
            ];
            let present = standard.into_iter().flatten().filter(|dir| dir.is_dir());
            places.extend(present.map(|dir| place(dir.to_string_lossy().into_owned())));
        }
        let scanned = self
            .hosts
            .get(host_id)
            .and_then(|host| host.scan.settled_tree());
        let exists = |path: &String| {
            if is_local {
                std::path::Path::new(path).is_dir()
            } else {
                is_known && scanned.is_some_and(|tree| tree.find_by_path(path).is_some())
            }
        };
        let in_home = |path: &String| {
            let inside = path.strip_prefix(home.as_str());
            let name = inside.and_then(|rest| rest.strip_prefix('/'));
            name.is_some_and(|name| !name.starts_with('.') && !name.contains('/'))
        };
        let collections = lenses.collections().into_iter();
        for path in collections.filter(in_home).filter(exists) {
            if places.iter().all(|known| known.path != path) {
                places.push(place(path));
            }
        }
        places
    }

    pub(super) fn render_browse_page(
        &mut self,
        ui: &mut egui::Ui,
        pane: &mut PaneState,
        theme: &Theme,
    ) {
        let host_id = pane.host_id.clone();
        let listens = !self.modal_open() && self.mark_editor.is_none();
        self.browse_at(&host_id);
        if self
            .places
            .as_ref()
            .is_none_or(|(known, at, _)| known != &host_id || at.elapsed().as_secs() >= 5)
        {
            let defaults = self.places(&host_id);
            let found = self
                .settings
                .places
                .get(&host_id)
                .map(|p| p.visible(&defaults))
                .unwrap_or(defaults);
            self.places = Some((host_id.clone(), std::time::Instant::now(), found));
        }
        let (Some(host), Some(browse)) = (self.hosts.get(&host_id), self.browse.get_mut(&host_id))
        else {
            return;
        };
        let lenses = host.lenses.as_ref().unwrap_or(&self.engine);
        let view = BrowseView {
            host,
            lenses: lenses.config(),
            sizes: host.scan.settled_tree().map(|tree| tree.as_ref()),
            show_volumes: !self
                .settings
                .places
                .get(&host_id)
                .is_some_and(|p| p.hide_volumes),
            places: self.places.as_ref().map_or(&[], |(_, _, places)| places),
            date_columns: &self.settings.date_columns,
            view_name: &mut self.studio.save_view_name,
            version_rule: self
                .settings
                .keep_latest
                .get_key_value(&browse.folder)
                .filter(|_| host_id == HostId::LOCAL)
                .map(|(folder, _)| folder.as_str()),
            is_local: host_id == HostId::LOCAL,
            listens,
        };
        match render_browse(ui, browse, pane, view, theme) {
            None => {}
            Some(BrowseAction::LensBar(action)) => self.run_lens_bar(pane, action),
            Some(BrowseAction::HideColumn { dimension, hidden }) => {
                self.hide_column(dimension, hidden);
            }
            Some(BrowseAction::DateColumn(date, shown)) => {
                if shown {
                    self.settings.date_columns.insert(date);
                } else {
                    self.settings.date_columns.remove(&date);
                }
                self.persist_settings();
            }
            Some(BrowseAction::ItemDates(entry, source)) => {
                self.item_dates = Some(crate::dates::ItemDates::new(host_id, entry, source));
            }
            Some(BrowseAction::NewLens) => self.open_new_lens(),
            Some(BrowseAction::OpenMenu { path, bytes }) => {
                self.open_path_popup(&host_id, path, bytes);
            }
            Some(BrowseAction::Mark {
                dimension,
                mark,
                path,
            }) => {
                let pattern = collapse_home(&path, &self.lenses_for(&host_id).config().home);
                self.assign_path_to_mark(dimension, mark, pattern);
            }
            Some(BrowseAction::Scan(folder)) => self.choose_scan(&host_id, folder),
            Some(BrowseAction::ChooseScan) => {
                let folder = browse.folder.clone();
                self.choose_scan(&host_id, folder);
            }
            Some(BrowseAction::EditPlaces) => self.edit_places(host_id),
            Some(BrowseAction::ScanHistory) => {
                self.scan_dialog = Some(super::scans::Dialog::History(host_id));
                let _ = self.worker.tx.send(WorkerCommand::ListSnapshots);
            }
            Some(BrowseAction::BackToLive) => {
                if let Some(host) = self.hosts.get_mut(&host_id) {
                    host.views_saved_disk = false;
                }
            }
            Some(BrowseAction::CancelScan) => {
                if let Some(host) = self.hosts.get_mut(&host_id) {
                    host.scan.cancel();
                    self.finish_scan(&host_id, crate::scan_history::Outcome::Cancelled);
                }
            }
            Some(BrowseAction::OpenPrivacySettings) => {
                self.report_launch(heft_scanner::open_privacy_settings());
            }
            Some(BrowseAction::Command(
                command @ (PathCommand::NewFolder
                | PathCommand::Rename
                | PathCommand::CopyTo
                | PathCommand::MoveTo),
            )) => self.run_file_command(&host_id, &command),
            Some(BrowseAction::Command(PathCommand::Stage)) => {
                if let Some(items) = self.checked_selection(&host_id) {
                    for item in items {
                        self.stage(item);
                    }
                }
            }
            Some(BrowseAction::Command(PathCommand::Trash)) => {
                if let Some(items) = self.checked_selection(&host_id) {
                    self.ask_or_remove(ConfirmDeleteModal {
                        host_id,
                        items,
                        mode: RemovalMode::Trash,
                    });
                }
            }
            Some(BrowseAction::Command(command)) => {
                self.run_path_command(&host_id, &mut pane.route, command);
            }
        }
    }

    pub(super) fn run_lens_bar(&mut self, pane: &mut PaneState, action: LensBarAction) {
        match action {
            LensBarAction::Changed => {
                pane.active_saved_view = None;
                self.apply_route(pane);
            }
            LensBarAction::NewLens => self.open_new_lens(),
            LensBarAction::SaveView(name) => self.save_view(pane, name),
            LensBarAction::ApplyView(name) => self.apply_view(pane, &name),
        }
    }

    fn checked_selection(&mut self, host_id: &HostId) -> Option<Vec<CollectorItem>> {
        let browse = self.browse.get(host_id)?;
        let checked: Result<Vec<_>, String> = browse
            .selection()
            .filter_map(|row| row.item())
            .map(|item| {
                if matches!(item.entry.kind, EntryKind::Link { .. }) {
                    return Err(tr!(cannot_remove_links).to_owned());
                }
                self.check_removal(host_id, &item.entry.path, item.bytes, item.entry.identity)
            })
            .collect();
        checked
            .map_err(|message| self.push_toast(message, true))
            .ok()
    }

    fn run_path_command(&mut self, host_id: &HostId, route: &mut LensRoute, command: PathCommand) {
        match command {
            PathCommand::RefreshFolder(folder) => self.choose_scan(host_id, folder),
            PathCommand::ReviewVersions(folder) => self.review_versions(folder),
            PathCommand::ShowInBrowse(path) => self.browse_at(host_id).show(route, &path),
            PathCommand::Open(folder) if host_id != &HostId::LOCAL => {
                self.browse_at(host_id).open_folder(route, &folder);
            }
            PathCommand::ShowContents(folder) => {
                self.browse_at(host_id).open_folder(route, &folder);
            }
            PathCommand::Open(path) => self.report_launch(heft_scanner::open_path(&path)),
            PathCommand::Reveal(path) => self.report_launch(heft_scanner::reveal_path(&path)),
            PathCommand::ShowOnly { dimension, mark } => route.narrow(&dimension, Some(&mark)),
            PathCommand::EditMark { dimension, paths } => {
                self.edit_path_marks(host_id, dimension, &paths);
            }
            PathCommand::Stage
            | PathCommand::Trash
            | PathCommand::NewFolder
            | PathCommand::Rename
            | PathCommand::CopyTo
            | PathCommand::MoveTo => {}
        }
    }

    pub(super) fn edit_path_marks(
        &mut self,
        host_id: &HostId,
        dimension: String,
        paths: &[String],
    ) {
        let lenses = self.lenses_for(host_id);
        let home = &lenses.config().home;
        let patterns = paths.iter().map(|path| collapse_home(path, home)).collect();
        let current = match paths {
            [one] => lenses.classify_path(one).remove(&dimension),
            _ => None,
        };
        self.edit_mark(dimension, patterns, current);
    }

    pub(super) fn edit_mark(
        &mut self,
        dimension: String,
        patterns: Vec<String>,
        current: Option<String>,
    ) {
        self.mark_editor = Some(MarkEditor {
            dimension,
            patterns,
            current,
            draft: String::new(),
            stage: EditorStage::Asked,
            anchor: None,
        });
    }

    pub(super) fn render_mark_editor(&mut self, ctx: &egui::Context, theme: &Theme) {
        let Some(mut editor) = self.mark_editor.take() else {
            return;
        };
        if editor.stage == EditorStage::Asked {
            editor.stage = EditorStage::Opening;
            editor.anchor = ctx.pointer_interact_pos();
            self.mark_editor = Some(editor);
            ctx.request_repaint();
            return;
        }
        let opened = editor.stage == EditorStage::Opening;
        let lenses = &self.lens_cfg;
        let shown = show_popup(
            ctx,
            "mark_editor",
            opened,
            PopupKind::Popup,
            editor.anchor,
            |ui| editor.show(ui, lenses, theme),
        );
        if matches!(shown, Some(Some(_))) {
            egui::Popup::close_id(ctx, egui::Id::unique("mark_editor"));
        }
        match shown {
            None => {}
            Some(None) => self.mark_editor = Some(editor),
            Some(Some(MarkEdit::Set { dimension, mark })) => {
                for pattern in editor.patterns {
                    self.assign_path_to_mark(dimension.clone(), mark.clone(), pattern);
                }
            }
            Some(Some(MarkEdit::Clear { dimension })) => {
                self.clear_marks(&dimension, &editor.patterns);
            }
        }
    }

    fn report_launch(&mut self, result: std::io::Result<()>) {
        if let Err(err) = result {
            self.push_toast(format!(tr!(open_failed_fmt), err = err), true);
        }
    }

    pub(super) fn open_path_popup(&mut self, host: &HostId, path: String, bytes: u64) {
        self.path_popup = Some(PathPopup {
            host: host.clone(),
            path,
            bytes,
            just_opened: true,
        });
    }

    pub(super) fn render_path_popup(&mut self, ctx: &egui::Context) {
        let Some(mut popup) = self.path_popup.take() else {
            return;
        };
        let opened = std::mem::take(&mut popup.just_opened);
        let menu = PathMenu {
            paths: std::slice::from_ref(&popup.path),
            marks: &self.lenses_for(&popup.host).classify_path(&popup.path),
            lenses: &self.lens_cfg,
            is_local: popup.host == HostId::LOCAL,
            is_app: false,
            is_folder: false,
            live_directory: false,
            in_browse: false,
            can_change: false,
        };
        let shown = show_popup(ctx, "path_popup", opened, PopupKind::Menu, None, |ui| {
            menu.show(ui)
        });
        match shown {
            None => {}
            Some(Some(PathCommand::Stage)) if self.pane.is_in_changes() => {
                self.collect_change(&popup.host, popup.path, popup.bytes);
            }
            Some(Some(PathCommand::Stage)) => {
                self.add_to_collector(&popup.host, popup.path, popup.bytes);
            }
            Some(Some(PathCommand::ShowInBrowse(path))) => self.show_in_browse(&popup.host, &path),
            Some(Some(command)) => {
                let mut route = std::mem::take(&mut self.pane.route);
                self.run_path_command(&popup.host, &mut route, command);
                self.pane.route = route;
            }
            Some(None) => self.path_popup = Some(popup),
        }
    }
}

#[cfg(test)]
mod popup_tests {
    use super::*;
    use egui::{Event, Pos2};

    #[test]
    fn mark_field_keeps_focus_through_click_and_typing() {
        let ctx = egui::Context::default();
        let theme = heft_ui::theme_for(Default::default());
        let mut lenses = heft_lenses::starter_config("/fixture");
        lenses.dimensions[0].dimension = "Reason".into();
        lenses.dimensions[0].derive = None;
        let mut editor = MarkEditor {
            dimension: "Reason".into(),
            patterns: vec!["~/sample".into()],
            current: None,
            draft: String::new(),
            stage: EditorStage::Opening,
            anchor: Some(Pos2::new(30.0, 30.0)),
        };
        let mut frame = |events, opened| {
            let mut result = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(800.0, 700.0),
                    )),
                    events,
                    ..Default::default()
                },
                |_| {
                    result = show_popup(
                        &ctx,
                        "mark_editor",
                        opened,
                        PopupKind::Popup,
                        editor.anchor,
                        |ui| editor.show(ui, &lenses, &theme),
                    );
                },
            );
            output.textures_delta.clear();
            let field = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == tr!(find_or_add_mark) => {
                    Some(text.pos + egui::vec2(5.0, 5.0))
                }
                _ => None,
            });
            (result, field)
        };
        frame(vec![], true);
        let pos = frame(vec![], false).1.unwrap();
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(
            vec![Event::PointerMoved(pos), button(true), button(false)],
            false,
        );
        assert!(frame(vec![], false).0.is_some());
        assert!(ctx.egui_wants_keyboard_input());
        frame(vec![Event::Text("fixture-reason".into())], false);
        let enter = Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let result = frame(vec![enter], false).0;
        assert_eq!(editor.draft, "fixture-reason");
        assert!(
            matches!(result,Some(Some(MarkEdit::Set {dimension,mark})) if dimension=="Reason" && mark=="fixture-reason")
        );
    }
}

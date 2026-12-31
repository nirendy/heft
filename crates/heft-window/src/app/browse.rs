use super::HeftApp;
use super::actions::{self, Shown};
use crate::browse::{BrowseSource, BrowseState};
use crate::state::{CollectorItem, ConfirmDeleteModal, PaneState, ResourcePage};
use crate::time_bar::ShownTime;
use crate::views::browse::{BrowseAction, BrowseView, ChartItem, render_browse};
use crate::views::lens_bar::LensBarAction;
use crate::views::mark_editor::{EditorStage, MarkEdit, MarkEditor, MarkTarget};
use crate::views::path_menu::{PathCommand, PathMenu, Removal};
use eframe::egui;
use egui::{Layout, PopupAnchor, PopupCloseBehavior, PopupKind, SetOpenCommand};
use heft_application::{BrowseReply, WorkerCommand};
use heft_core::HostId;
use heft_core::Resource;
use heft_core::action::RemovalMode;
use heft_core::format::expand_home;
use heft_core::listing::{Entry, ListError, ListTarget};
use heft_lenses::{LensEngine, LensRoute};
use heft_ui::{Theme, tr};
use std::sync::Arc;

pub(super) struct PathPopup {
    host: HostId,
    item: ChartItem,
    entry: Option<Entry>,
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
    .close_behavior(match kind {
        PopupKind::Popup => PopupCloseBehavior::CloseOnClickOutside,
        PopupKind::Menu | PopupKind::Tooltip => PopupCloseBehavior::CloseOnClick,
    })
    .layout(Layout::top_down_justified(egui::Align::Min))
    .style(egui::containers::menu::menu_style)
    .open_memory(opened.then_some(SetOpenCommand::Bool(true)))
    .show(add)
    .map(|shown| shown.inner)
}

impl HeftApp {
    pub(super) fn browse_visible(&self) -> bool {
        self.pane.is_browsing()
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
        self.poll_time_bar(&host_id);
        let Some(host) = self.hosts.get(&host_id) else {
            return;
        };
        let Some(bar) = self.time_bars.get(&host_id) else {
            return;
        };
        let Some(trees) = bar.trees(&host.scan) else {
            return;
        };
        let evidence = BrowseSource {
            sizes: trees.sizes,
            before: trees.before,
            is_saved: *bar.shown() != ShownTime::Now,
            preview: host.scan.running() && *bar.shown() == ShownTime::Now,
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
        if let Some(browse) = self.browse.get_mut(host_id) {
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
            let lenses = Arc::new(lenses);
            host.scan.refresh_audit(&self.worker, &lenses);
            host.lenses = Some(lenses);
            self.default_favorites = None;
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
        self.pane
            .open(Resource::Disk, ResourcePage::Live, &self.lens_cfg);
        let mut route = std::mem::take(&mut self.pane.route);
        self.browse_at(host_id).show(&mut route, path);
        self.pane.route = route;
    }

    fn default_favorites(&self, host_id: &HostId) -> Vec<String> {
        let lenses = self.lenses_for(host_id).config();
        let home = &lenses.home;
        let is_local = host_id == &HostId::LOCAL;
        let is_known = is_local || self.hosts.get(host_id).is_some_and(|h| h.lenses.is_some());
        let mut favorites = Vec::new();
        if is_known {
            favorites.push(home.clone());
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
            for dir in present {
                let path = dir.to_string_lossy().into_owned();
                if !favorites.contains(&path) {
                    favorites.push(path);
                }
            }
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
            if !favorites.contains(&path) {
                favorites.push(path);
            }
        }
        favorites
    }

    pub(super) fn render_browse_page(
        &mut self,
        ui: &mut egui::Ui,
        pane: &mut PaneState,
        theme: &Theme,
    ) {
        let host_id = pane.host_id.clone();
        self.browse_at(&host_id);
        if !self.settings.favorites.contains_key(&host_id)
            && self
                .default_favorites
                .as_ref()
                .is_none_or(|(known, at, _)| known != &host_id || at.elapsed().as_secs() >= 5)
        {
            let found = self.default_favorites(&host_id);
            self.default_favorites = Some((host_id.clone(), std::time::Instant::now(), found));
        }
        let (Some(host), Some(browse), Some(bar)) = (
            self.hosts.get(&host_id),
            self.browse.get_mut(&host_id),
            self.time_bars.get(&host_id),
        ) else {
            return;
        };
        let trees = bar.trees(&host.scan);
        let past = bar.shown().shown_scan();
        let past = past.and_then(|id| self.snapshots.iter().find(|meta| meta.id == id));
        let lenses = host.lenses.as_ref().unwrap_or(&self.engine);
        let refuse = |entry: &Entry| actions::refusal(lenses, entry);
        let favorites = self
            .settings
            .favorites
            .get(&host_id)
            .map(Vec::as_slice)
            .or_else(|| {
                self.default_favorites
                    .as_ref()
                    .map(|(_, _, paths)| paths.as_slice())
            })
            .unwrap_or_default();
        let view = BrowseView {
            show_free_space: !self.settings.hidden_capacity.contains(&Resource::Disk),
            refuse: &refuse,
            host,
            lenses: lenses.config(),
            sizes: trees
                .as_ref()
                .and_then(|trees| trees.sizes)
                .map(|tree| tree.as_ref()),
            favorites,
            last_scan: bar.favorite_baseline(),
            is_local: host_id == HostId::LOCAL,
            is_opening_scans: trees.is_none(),
            past_ms: past.map(|meta| meta.created_at_ms),
        };
        match render_browse(ui, browse, pane, view, theme) {
            None => {}
            Some(BrowseAction::LoadFavoriteSizes) => {
                if let Some(bar) = self.time_bars.get_mut(&host_id) {
                    bar.load_favorites = true;
                }
            }
            Some(BrowseAction::ToggleFavorite(path)) => {
                let mut paths = favorites.to_vec();
                if let Some(index) = paths.iter().position(|known| known == &path) {
                    paths.remove(index);
                } else {
                    paths.push(path);
                }
                self.settings.favorites.insert(host_id, paths);
                self.persist_settings();
            }
            Some(BrowseAction::ShowFreeSpace(show)) => {
                self.show_capacity(Resource::Disk, show);
            }
            Some(BrowseAction::HideColumn { dimension, hidden }) => {
                self.hide_column(dimension, hidden);
            }
            Some(BrowseAction::NewLens) => self.open_new_lens(),
            Some(BrowseAction::OpenMenu(item)) => {
                let target = ListTarget::Paths(vec![item.path.clone()]);
                let listed = (host_id == HostId::LOCAL).then(|| heft_scanner::list(&target));
                let entry = listed.and_then(|entries| entries.ok()?.pop());
                self.path_popup = Some(PathPopup {
                    host: host_id,
                    item,
                    entry,
                    just_opened: true,
                });
            }
            Some(BrowseAction::Scan(folder)) => {
                self.show_time(&host_id, ShownTime::Now);
                self.save_after_scan.remove(&host_id);
                self.scan_inside(&host_id, &folder);
            }
            Some(BrowseAction::CancelScan) => {
                self.save_after_scan.remove(&host_id);
                if let Some(host) = self.hosts.get_mut(&host_id) {
                    host.scan.cancel();
                }
                self.refresh_scan_audit(&host_id);
            }
            Some(BrowseAction::OpenPrivacySettings) => {
                self.report_launch(heft_scanner::open_privacy_settings());
            }
            Some(BrowseAction::Command(PathCommand::Stage)) => {
                if let Some(items) = self.checked_selection(&host_id, &pane.route) {
                    for item in items {
                        self.stage(item);
                    }
                }
            }
            Some(BrowseAction::Command(PathCommand::Trash)) => {
                if let Some(items) = self.checked_selection(&host_id, &pane.route) {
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
                pane.regroup();
            }
            LensBarAction::GroupProcesses(grouping) => {
                if let Some(resource) = pane.resource_tab.process_resource() {
                    pane.group_processes(resource, grouping);
                }
            }
            LensBarAction::NewLens => self.open_new_lens(),
            LensBarAction::SaveView { name, route } => self.save_view(pane, name, route),
            LensBarAction::RenameView { from, to } => self.rename_view(pane, &from, to),
            LensBarAction::DeleteView(name) => self.delete_view(pane, &name),
            LensBarAction::ApplyView(name) => self.apply_view(pane, &name),
        }
    }

    pub(super) fn scan_inside(&mut self, host_id: &HostId, folder: &str) {
        if !self.can_scan(host_id) {
            return;
        }
        let options = self.settings.to_scan_options();
        let Some(host) = self.hosts.get_mut(host_id) else {
            return;
        };
        host.last_error = None;
        let started = host.scan.start_inside(&self.worker, folder, options);
        if let Err(failure) = started {
            self.show_scan_failure(host_id, failure);
        }
    }

    fn checked_selection(
        &mut self,
        host_id: &HostId,
        route: &LensRoute,
    ) -> Option<Vec<CollectorItem>> {
        let browse = self.browse.get(host_id)?;
        let checked: Result<Vec<_>, String> = browse
            .selection()
            .filter_map(|row| row.item())
            .map(|item| {
                if let Some(reason) = actions::refusal(self.lenses_for(host_id), &item.entry) {
                    return Err(reason);
                }
                let path = &item.entry.path;
                let shown = Shown {
                    bytes: item.bytes,
                    may_be_a_part: !route.is_empty() && item.entry.leads_to_folder(),
                };
                self.check_removal(host_id, path, shown, item.entry.identity)
            })
            .collect();
        checked
            .map_err(|message| self.push_toast(message, true))
            .ok()
    }

    fn run_path_command(&mut self, host_id: &HostId, route: &mut LensRoute, command: PathCommand) {
        match command {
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
                self.edit_marks(host_id, dimension, MarkTarget::Paths(paths));
            }
            PathCommand::Stage | PathCommand::Trash => {}
        }
    }

    pub(super) fn edit_marks(&mut self, host_id: &HostId, dimension: String, target: MarkTarget) {
        let lenses = self.lenses_for(host_id);
        let editor = MarkEditor::new(host_id.clone(), dimension, target, lenses);
        self.mark_editor = Some(editor);
    }

    fn would_mark(&self, editor: &MarkEditor, dimension: &str, mark: &str) -> bool {
        let mut rules = self.lenses_for(&editor.host_id).config().clone();
        let is_set = rules.set_mark(dimension, mark, &editor.paths, &editor.rules);
        is_set
            && LensEngine::new(rules).is_ok_and(|engine| {
                let marks = editor.target.marks(&engine);
                let mut found = marks.iter().map(|marks| marks.get(dimension));
                found.all(|found| found.is_some_and(|found| found == mark))
            })
    }

    fn mark_items(&mut self, mut editor: MarkEditor, dimension: String, mark: String) {
        if !self.would_mark(&editor, &dimension, &mark) {
            editor.is_refused = true;
            self.mark_editor = Some(editor);
            return;
        }
        self.set_mark(&dimension, &mark, &editor.paths, &editor.rules);
        let shown = self.lens_cfg.dimension(&editor.dimension);
        let follows = shown.and_then(|dim| dim.derive.as_ref());
        if follows.is_some_and(|rule| rule.from == dimension && rule.mark_for(&mark).is_none()) {
            editor.marks.insert(dimension, mark);
            editor.draft.clear();
            editor.stage = EditorStage::Opening;
            self.mark_editor = Some(editor);
        }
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
        match shown {
            None => {}
            Some(None) => self.mark_editor = Some(editor),
            Some(Some(MarkEdit::Set { dimension, mark })) => {
                self.mark_items(editor, dimension, mark);
            }
            Some(Some(MarkEdit::Clear { dimension })) => {
                self.clear_marks(&dimension, &editor.paths);
            }
            Some(Some(MarkEdit::Follow {
                dimension,
                source,
                mark,
            })) => self.follow_mark(&dimension, &source, mark),
        }
    }

    pub(super) fn report_launch(&mut self, result: std::io::Result<()>) {
        if let Err(err) = result {
            self.push_toast(format!(tr!(open_failed_fmt), err = err), true);
        }
    }

    pub(super) fn render_path_popup(&mut self, ctx: &egui::Context) {
        let Some(mut popup) = self.path_popup.take() else {
            return;
        };
        let opened = std::mem::take(&mut popup.just_opened);
        let bar = self.time_bars.get(&popup.host);
        let shows_now = bar.is_none_or(|bar| bar.shown().shown_scan().is_none());
        let scanning = self
            .hosts
            .get(&popup.host)
            .is_some_and(|host| host.scan.running());
        let removal = Removal::new(
            popup.host == HostId::LOCAL && shows_now && !scanning,
            || {
                let lenses = self.lenses_for(&popup.host);
                popup.entry.as_ref().map_or_else(
                    || Some(tr!(item_gone).to_owned()),
                    |entry| actions::refusal(lenses, entry),
                )
            },
        );
        let ChartItem {
            path, is_folder, ..
        } = &popup.item;
        let is_app = *is_folder && path.ends_with(".app");
        let menu = PathMenu {
            removal: &removal,
            paths: std::slice::from_ref(path),
            marks: &self.lenses_for(&popup.host).classify_path(path),
            lenses: &self.lens_cfg,
            is_local: popup.host == HostId::LOCAL,
            is_app,
            is_folder: *is_folder,
        };
        let shown = show_popup(ctx, "path_popup", opened, PopupKind::Menu, None, |ui| {
            menu.show(ui)
        });
        match shown {
            None => {}
            Some(Some(command @ (PathCommand::Stage | PathCommand::Trash))) => {
                let shown = Shown {
                    bytes: Some(popup.item.bytes),
                    may_be_a_part: *is_folder && !self.pane.route.is_empty(),
                };
                let identity = popup.entry.and_then(|entry| entry.identity);
                match self.check_removal(&popup.host, &popup.item.path, shown, identity) {
                    Err(message) => self.push_toast(message, true),
                    Ok(item) if matches!(command, PathCommand::Stage) => self.stage(item),
                    Ok(item) => self.ask_or_remove(ConfirmDeleteModal {
                        host_id: popup.host,
                        items: vec![item],
                        mode: RemovalMode::Trash,
                    }),
                }
            }
            Some(Some(command)) => {
                let mut route = std::mem::take(&mut self.pane.route);
                if matches!(command, PathCommand::Open(_)) && *is_folder && !is_app {
                    let browse = self.browse_at(&popup.host);
                    browse.open_address(&mut route, &popup.item.address);
                } else {
                    self.run_path_command(&popup.host, &mut route, command);
                }
                self.pane.route = route;
            }
            Some(None) => self.path_popup = Some(popup),
        }
    }
}

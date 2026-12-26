use super::HeftApp;
use crate::browse::{BrowseSource, BrowseState};
use crate::state::{CollectorItem, ConfirmDeleteModal, PaneState, ResourcePage, ResourceTab};
use crate::views::browse::{BrowseAction, BrowseView, FolderPlace, render_browse};
use crate::views::lens_bar::LensBarAction;
use crate::views::mark_editor::{EditorStage, MarkEdit, MarkEditor, NoteDraft, Reasons};
use crate::views::path_menu::{PathCommand, PathMenu};
use crate::views::why::Why;
use eframe::egui;
use egui::{Layout, PopupAnchor, PopupCloseBehavior, PopupKind, SetOpenCommand};
use heft_application::explain::{about_path, about_process};
use heft_application::{BrowseReply, WorkerCommand};
use heft_core::HostId;
use heft_core::Resource;
use heft_core::action::RemovalMode;
use heft_core::format::{collapse_home, expand_home};
use heft_core::listing::{EntryKind, ListError};
use heft_core::resources::ProcessInfo;
use heft_core::tree::DiskTree;
use heft_lenses::{LensEngine, LensRoute, MarkedPlace, Reach, RuleScope, Seen};
use heft_ui::{Theme, tr};
use std::sync::Arc;

pub(super) struct PathPopup {
    host: HostId,
    path: String,
    bytes: u64,
    just_opened: bool,
}

pub(super) enum Marked {
    Path(String),
    Process(Box<ProcessInfo>, Resource),
}

struct HostEvidence {
    label: String,
    lenses: Arc<LensEngine>,
    tree: Option<Arc<DiskTree>>,
    processes: Vec<ProcessInfo>,
}

impl HostEvidence {
    fn seen(&self) -> Seen<'_> {
        Seen {
            tree: self.tree.as_deref(),
            processes: &self.processes,
        }
    }
}

fn work_out_why(
    own: &HostEvidence,
    others: &[HostEvidence],
    dimension: &str,
    subject: &Marked,
) -> Option<Why> {
    let (lenses, seen) = (&own.lenses, own.seen());
    let explanation = match subject {
        Marked::Path(path) => about_path(lenses, path, Some(dimension), seen),
        Marked::Process(process, resource) => {
            about_process(lenses, process, *resource, Some(dimension), seen)
        }
    }
    .ok()?;
    let mut other_hosts = Vec::new();
    for change in &explanation.corrections {
        let pattern = collapse_home(&change.pattern, &explanation.home);
        for host in others {
            let scope = RuleScope::EveryHost;
            let place = MarkedPlace {
                pattern: &pattern,
                host: lenses.host(),
                home: &host.lenses.config().home,
            };
            let reach = host
                .lenses
                .reach(&change.dimension, &place, scope, host.seen());
            let is_touched = |reach: &Reach| {
                !reach.processes.is_empty() || reach.files.is_some_and(|files| files.count > 0)
            };
            other_hosts.extend(
                reach
                    .ok()
                    .filter(is_touched)
                    .map(|r| (host.label.clone(), r)),
            );
        }
    }
    Some(Why {
        explanation,
        other_hosts,
    })
}

fn show_popup<R>(
    ctx: &egui::Context,
    name: &str,
    opened: bool,
    kind: PopupKind,
    anchor: Option<egui::Pos2>,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    let closes = match kind {
        PopupKind::Popup => PopupCloseBehavior::CloseOnClickOutside,
        PopupKind::Menu | PopupKind::Tooltip => PopupCloseBehavior::CloseOnClick,
    };
    egui::Popup::new(
        egui::Id::unique(name),
        ctx.clone(),
        anchor.map_or(PopupAnchor::PointerFixed, PopupAnchor::Position),
        egui::LayerId::background(),
    )
    .kind(kind)
    .close_behavior(closes)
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

    fn browse_start(&self, host_id: &HostId) -> String {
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
        if let Some(browse) = self.browse.get_mut(host_id) {
            browse.receive(ticket, reply);
        }
        if let Some(home) = home {
            self.learn_home(host_id, &home);
        }
    }

    pub(super) fn learn_home(&mut self, host_id: &HostId, home: &str) {
        let Ok(lenses) = self.engine.at(host_id, home) else {
            return;
        };
        if let Some(host) = self.hosts.get_mut(host_id) {
            let lenses = Arc::new(lenses);
            host.scan.refresh_audit(&self.worker, &lenses);
            host.lenses = Some(lenses);
            self.places = None;
        }
        if &self.pane.host_id == host_id {
            for rows in &mut self.pane.process_rows {
                rows.forget_marks();
            }
            self.rebuild_pane_for_host(host_id);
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

    fn places(&self, host_id: &HostId) -> Vec<FolderPlace> {
        let lenses = self.lenses_for(host_id);
        let home = &lenses.config().home;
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
        let collections = lenses.collections().iter().cloned();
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
            let found = self.places(&host_id);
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
            engine: lenses,
            sizes: host.scan.settled_tree().map(|tree| tree.as_ref()),
            places: self.places.as_ref().map_or(&[], |(_, _, places)| places),
            view_name: &mut self.studio.save_view_name,
            is_local: host_id == HostId::LOCAL,
            listens,
        };
        match render_browse(ui, browse, pane, view, theme) {
            None => {}
            Some(BrowseAction::LensBar(action)) => self.run_lens_bar(pane, action),
            Some(BrowseAction::HideColumn { dimension, hidden }) => {
                self.hide_column(dimension, hidden);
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
                self.assign_path_to_mark(&host_id, dimension, mark, pattern);
            }
            Some(BrowseAction::Scan(folder)) => self.scan_inside(&host_id, &folder),
            Some(BrowseAction::BackToLive) => {
                if let Some(host) = self.hosts.get_mut(&host_id) {
                    host.views_saved_disk = false;
                }
            }
            Some(BrowseAction::CancelScan) => {
                if let Some(host) = self.hosts.get_mut(&host_id) {
                    host.scan.cancel();
                }
            }
            Some(BrowseAction::OpenPrivacySettings) => {
                self.report_launch(heft_scanner::open_privacy_settings());
            }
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

    pub(super) fn scan_inside(&mut self, host_id: &HostId, folder: &str) {
        self.ensure_remote_agent_if_needed(host_id);
        let options = self.settings.to_scan_options();
        let lenses = self.lenses_for(host_id).clone();
        let Some(host) = self.hosts.get_mut(host_id) else {
            return;
        };
        host.last_error = None;
        let started = host
            .scan
            .start_inside(&self.worker, folder, options, &lenses);
        if let Err(failure) = started {
            self.show_scan_failure(host_id, failure);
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
            PathCommand::Stage | PathCommand::Trash => {}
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
        let note = NoteDraft::read(lenses, &dimension, paths);
        let subject = match paths {
            [one] => Some(Marked::Path(one.clone())),
            _ => None,
        };
        self.edit_mark(host_id, dimension, patterns, current, subject);
        if let Some(editor) = &mut self.mark_editor {
            editor.note = note;
        }
    }

    pub(super) fn edit_mark(
        &mut self,
        host_id: &HostId,
        dimension: String,
        patterns: Vec<String>,
        current: Option<String>,
        subject: Option<Marked>,
    ) {
        let label = self.hosts.get(host_id).map(|h| h.profile.label.clone());
        let lenses = self.lenses_for(host_id).config();
        let only_here = lenses.written_in(&dimension).is_some_and(|dim| {
            patterns.iter().any(|pattern| {
                let place = MarkedPlace {
                    pattern,
                    host: host_id,
                    home: &lenses.home,
                };
                let note = dim.own_note(&place).map(|(scope, _)| scope);
                [dim.mark_scope(&place), note].contains(&Some(RuleScope::ThisHost))
            })
        });
        self.mark_editor = Some(MarkEditor {
            why: match subject {
                Some(subject) => self.ask_why(host_id, &dimension, subject),
                None => Reasons::NotAsked,
            },
            dimension,
            patterns,
            current,
            draft: String::new(),
            note: None,
            stage: EditorStage::Asked,
            anchor: None,
            host: host_id.clone(),
            home: self.lenses_for(host_id).config().home.clone(),
            host_label: label.filter(|_| only_here || self.hosts.len() > 1),
            only_here,
        });
    }

    fn evidence(&self, host_id: &HostId) -> Option<HostEvidence> {
        let host = self.hosts.get(host_id)?;
        let pinned = self.pane.pinned_sample.as_deref();
        let pinned = pinned.filter(|_| &self.pane.host_id == host_id);
        let sample = pinned.or(host.telemetry_history.latest());
        Some(HostEvidence {
            label: host.profile.label.clone(),
            lenses: self.lenses_for(host_id).clone(),
            tree: host.scan.settled_tree().cloned(),
            processes: sample.map_or_else(Vec::new, |sample| sample.processes.clone()),
        })
    }

    fn ask_why(&self, host_id: &HostId, dimension: &str, subject: Marked) -> Reasons {
        let Some(own) = self.evidence(host_id) else {
            return Reasons::NotAsked;
        };
        let knows_home = |id: &&HostId| self.hosts.get(id).is_some_and(|h| h.lenses.is_some());
        let others = self.hosts.keys().filter(|id| *id != host_id);
        let others = others.filter(|id| *id == &HostId::LOCAL || knows_home(id));
        let others: Vec<_> = others.filter_map(|id| self.evidence(id)).collect();
        let dimension = dimension.to_owned();
        let (answer, reasons) = std::sync::mpsc::channel();
        let ctx = self.lens_file.ctx.clone();
        std::thread::spawn(move || {
            if let Some(why) = work_out_why(&own, &others, &dimension, &subject) {
                let _ = answer.send(why);
                ctx.request_repaint();
            }
        });
        Reasons::Asked(reasons)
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
            Some(Some(edit)) => self.keep_mark_edit(edit, &editor),
        }
    }

    fn keep_mark_edit(&mut self, edit: MarkEdit, editor: &MarkEditor) {
        let scope = editor.scope();
        let mut mark_all = |dimension: &str, mark: Option<&str>| {
            for pattern in &editor.patterns {
                self.set_mark(&editor.host, dimension, pattern, mark, scope);
            }
        };
        let note = editor.note.as_ref();
        let (dimension, text) = match edit {
            MarkEdit::Set { dimension, mark } => {
                mark_all(&dimension, Some(&mark));
                self.keep_lens_rules(format!(
                    tr!(categorized_fmt),
                    dimension = dimension,
                    mark = mark,
                    pattern = editor.patterns.join(", ")
                ));
                (dimension, note.and_then(|note| note.to_keep(scope)))
            }
            MarkEdit::Clear { dimension } => {
                mark_all(&dimension, None);
                self.keep_lens_rules(format!(tr!(mark_removed_fmt), dimension = dimension));
                (dimension, note.and_then(NoteDraft::changed))
            }
            MarkEdit::FollowParent { dimension } => {
                if let Ok(dim) = self.lens_cfg.dimension_mut(&dimension) {
                    dim.policy.from_parent = true;
                }
                self.keep_lens_rules(format!(tr!(parent_marks_on_fmt), dimension = dimension));
                (dimension, None)
            }
            MarkEdit::Note { dimension } => (dimension, note.and_then(NoteDraft::changed)),
        };
        if let Some(text) = text {
            self.write_notes(editor, &dimension, text);
        }
    }

    fn write_notes(&mut self, editor: &MarkEditor, dimension: &str, text: &str) {
        let note = Some(text).filter(|text| !text.is_empty());
        let written = editor.with_note(&self.lens_cfg, dimension, note);
        match written {
            Ok(lenses) => {
                self.lens_cfg = lenses;
                let done = note.map_or(tr!(note_removed), |_| tr!(note_saved));
                self.keep_lens_rules(done.to_owned());
            }
            Err(err) => self.push_toast(format!(tr!(note_failed_fmt), err = err), true),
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
            in_browse: false,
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

use super::HeftApp;
use crate::state::{CollectorItem, ConfirmDeleteModal, DiskSubPage, ResourceTab};
use crate::views::files::{FilesAction, FilesView, render_files};
use crate::views::path_menu::{PathCommand, PathMenu};
use eframe::egui;
use egui::{Layout, PopupAnchor, PopupKind, SetOpenCommand};
use heft_application::WorkerCommand;
use heft_core::HostId;
use heft_core::action::RemovalMode;
use heft_core::listing::EntryKind;
use heft_ui::{Theme, tr};

pub(super) struct PathPopup {
    host: HostId,
    path: String,
    bytes: u64,
    just_opened: bool,
}

impl HeftApp {
    pub(super) fn files_visible(&self) -> bool {
        self.pane.host_id == HostId::LOCAL
            && self.pane.resource_tab == ResourceTab::Disk
            && self.pane.disk_sub_page == DiskSubPage::Files
    }

    pub(super) fn poll_files(&mut self, ctx: &egui::Context) {
        if !self.files_visible() {
            return;
        }
        let sizes = self
            .hosts
            .get(&HostId::LOCAL)
            .and_then(|host| host.scan.settled_tree());
        if let Some(request) = self.files.next_request(&HostId::LOCAL, sizes, &self.engine) {
            let _ = self.worker.tx.send(WorkerCommand::Browse(request));
        }
        if let Some(wait) = self.files.next_refresh() {
            ctx.request_repaint_after(wait);
        }
    }

    pub(super) fn show_in_files(&mut self, path: &str) {
        self.pane.resource_tab = ResourceTab::Disk;
        self.pane.disk_sub_page = DiskSubPage::Files;
        self.files.show(path);
    }

    pub(super) fn render_files_page(&mut self, ui: &mut egui::Ui, theme: &Theme) {
        let listens = !self.modal_open();
        let Some(host) = self.hosts.get(&HostId::LOCAL) else {
            return;
        };
        let view = FilesView {
            host,
            lenses: &self.lens_cfg,
            sizes: host.scan.settled_tree().map(|tree| tree.as_ref()),
            listens,
        };
        match render_files(ui, &mut self.files, &view, theme) {
            None => {}
            Some(FilesAction::Scan(folder)) => self.scan_inside(&folder),
            Some(FilesAction::CancelScan) => {
                if let Some(host) = self.hosts.get_mut(&HostId::LOCAL) {
                    host.scan.cancel();
                }
            }
            Some(FilesAction::OpenPrivacySettings) => {
                self.report_launch(heft_scanner::open_privacy_settings());
            }
            Some(FilesAction::Command(PathCommand::Stage)) => {
                if let Some(items) = self.checked_selection() {
                    for item in items {
                        self.stage(item);
                    }
                }
            }
            Some(FilesAction::Command(PathCommand::Trash)) => {
                if let Some(items) = self.checked_selection() {
                    self.ask_or_remove(ConfirmDeleteModal {
                        host_id: HostId::LOCAL,
                        items,
                        mode: RemovalMode::Trash,
                    });
                }
            }
            Some(FilesAction::Command(command)) => self.run_path_command(command),
        }
    }

    fn scan_inside(&mut self, folder: &str) {
        let options = self.settings.to_scan_options();
        let Some(host) = self.hosts.get_mut(&HostId::LOCAL) else {
            return;
        };
        host.last_error = None;
        let started = host
            .scan
            .start_inside(&self.worker, folder, options, &self.lens_cfg);
        if let Err(failure) = started {
            self.show_scan_failure(&HostId::LOCAL, failure);
        }
    }

    fn checked_selection(&mut self) -> Option<Vec<CollectorItem>> {
        let checked: Result<Vec<_>, String> = self
            .files
            .selection()
            .map(|row| {
                if matches!(row.entry.kind, EntryKind::Link { .. }) {
                    return Err(tr!(cannot_remove_links).to_owned());
                }
                self.check_removal(
                    &HostId::LOCAL,
                    &row.entry.path,
                    row.bytes,
                    row.entry.identity,
                )
            })
            .collect();
        checked
            .map_err(|message| self.push_toast(message, true))
            .ok()
    }

    fn run_path_command(&mut self, command: PathCommand) {
        match command {
            PathCommand::ShowInFiles(path) => self.show_in_files(&path),
            PathCommand::ShowContents(folder) => self.files.open_folder(&folder),
            PathCommand::Open(path) => self.report_launch(heft_scanner::open_path(&path)),
            PathCommand::Reveal(path) => self.report_launch(heft_scanner::reveal_path(&path)),
            PathCommand::ShowOnly { dimension, mark } => {
                self.files.filters.insert(dimension, Some(mark));
            }
            PathCommand::Mark {
                dimension,
                mark,
                paths,
            } => {
                for path in paths {
                    self.assign_path_to_mark(dimension.clone(), mark.clone(), path);
                }
            }
            PathCommand::Stage | PathCommand::Trash => {}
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
            marks: &self.engine.classify_path(&popup.path),
            lenses: &self.lens_cfg,
            is_local: popup.host == HostId::LOCAL,
            is_app: false,
            in_files: false,
        };
        let shown = egui::Popup::new(
            egui::Id::unique("path_popup"),
            ctx.clone(),
            PopupAnchor::PointerFixed,
            egui::LayerId::background(),
        )
        .kind(PopupKind::Menu)
        .layout(Layout::top_down_justified(egui::Align::Min))
        .style(egui::containers::menu::menu_style)
        .open_memory(opened.then_some(SetOpenCommand::Bool(true)))
        .show(|ui| menu.show(ui));
        let Some(shown) = shown else {
            return;
        };
        match shown.inner {
            Some(PathCommand::Stage) if self.pane.is_in_changes() => {
                self.collect_change(&popup.host, popup.path, popup.bytes);
            }
            Some(PathCommand::Stage) => {
                self.add_to_collector(&popup.host, popup.path, popup.bytes);
            }
            Some(command) => self.run_path_command(command),
            None => self.path_popup = Some(popup),
        }
    }
}

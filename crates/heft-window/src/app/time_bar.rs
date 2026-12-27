use super::HeftApp;
use crate::state::{PaneState, ResourcePage};
use crate::time_bar::{ShownTime, TimeBar};
use crate::views::time_bar::{TimeBarAction, TimeBarView};
use eframe::egui;
use heft_application::{FreeSpace, SnapshotSlot, WorkerCommand};
use heft_core::snapshot::{SnapshotMeta, SnapshotScope};
use heft_core::{HostId, Resource};
use heft_ui::Theme;

impl HeftApp {
    fn time_bar_at(&mut self, host_id: &HostId) -> &mut TimeBar {
        self.time_bars.entry(host_id.clone()).or_default()
    }

    pub(super) fn poll_time_bar(&mut self, host_id: &HostId) {
        let bar = self.time_bar_at(host_id);
        let missing = bar.scans_to_load();
        if let Some(span) = bar.free_space_to_read(now_ms()) {
            let _ = self.worker.tx.send(WorkerCommand::ReadFreeSpace {
                host_id: host_id.clone(),
                close: span.from..span.to,
            });
        }
        for id in missing {
            let slot = SnapshotSlot::TimeBar;
            let _ = self
                .worker
                .tx
                .send(WorkerCommand::LoadSnapshot { id, slot });
        }
        let now = self
            .hosts
            .get(host_id)
            .and_then(|host| host.scan.settled_tree());
        let (Some(bar), Some(browse)) = (
            self.time_bars.get_mut(host_id),
            self.browse.get_mut(host_id),
        ) else {
            return;
        };
        if let Some(folder) = bar.folder_in_every_scan(now, &browse.folder) {
            browse.open_folder(&self.pane.route, &folder);
        }
    }

    pub(super) fn show_time(&mut self, host_id: &HostId, shown: ShownTime) {
        let compares = matches!(shown, ShownTime::Change { .. });
        self.browse_at(host_id).put_changes_first(compares);
        self.time_bar_at(host_id).show(shown);
    }

    pub(super) fn open_saved_scan(&mut self, pane: &mut PaneState, id: &str) {
        let known = self.change.snapshots.iter().find(|meta| meta.id == id);
        let Some(host_id) = known.map(|meta| meta.host_id.clone()) else {
            return;
        };
        pane.host_id = host_id.clone();
        pane.open(Resource::Disk, ResourcePage::Live);
        self.show_time(&host_id, ShownTime::Scan(id.to_owned()));
    }

    pub(super) fn receive_free_space(&mut self, host_id: &HostId, history: Vec<FreeSpace>) {
        self.time_bar_at(host_id).free = history;
    }

    pub(super) fn close_scan(&mut self, id: &str) {
        let shows_it = |(host_id, bar): (&HostId, &TimeBar)| {
            let is_shown = bar.shown().uses(id);
            is_shown.then(|| host_id.clone())
        };
        let hosts: Vec<HostId> = self.time_bars.iter().filter_map(shows_it).collect();
        for host_id in hosts {
            self.show_time(&host_id, ShownTime::Now);
        }
    }

    pub(super) fn finish_scan_for_time_bar(&mut self, host_id: &HostId) {
        let host = self.hosts.get(host_id);
        if host.is_none_or(|host| host.scan.live_disk().is_none()) {
            return;
        }
        self.time_bar_at(host_id).scanned_at = Some(now_ms());
        if self
            .save_after_scan
            .take_if(|host| host == host_id)
            .is_some()
        {
            let scope = SnapshotScope::only(Resource::Disk);
            self.save_host_snapshot(host_id, String::new(), scope);
        }
    }

    pub(super) fn render_time_bar(&mut self, ui: &mut egui::Ui, host_id: &HostId, theme: &Theme) {
        let mut bar = std::mem::take(self.time_bar_at(host_id));
        let Some(host) = self.hosts.get(host_id) else {
            return;
        };
        let latest = host.telemetry_history.latest();
        let volume = latest.and_then(|sample| sample.volume_for_path("/"));
        let is_loading = bar.trees(host.scan.settled_tree()).is_none();
        let browse = self.browse.get(host_id);
        let scans = scans_of(&self.change.snapshots, host_id);
        let saved_at = scans.last().map(|scan| scan.created_at_ms);
        let is_saved = saved_at >= bar.scanned_at;
        let view = TimeBarView {
            scans,
            home: &self.lenses_for(host_id).config().home,
            free_now: volume.map(|volume| volume.available_bytes),
            has_live_scan: host.scan.live_disk().is_some() && !is_saved,
            is_scanning: host.scan.running(),
            is_loading: is_loading || browse.is_some_and(|b| b.waiting_for().is_some()),
            comparison: browse.and_then(|browse| browse.comparison()),
            now_ms: now_ms(),
        };
        let action = view.show(ui, &mut bar, theme);
        *self.time_bar_at(host_id) = bar;
        if let Some(action) = action {
            self.run_time_bar(host_id, action);
        }
    }

    fn run_time_bar(&mut self, host_id: &HostId, action: TimeBarAction) {
        let command = match action {
            TimeBarAction::Show(shown) => return self.show_time(host_id, shown),
            TimeBarAction::Scan => return self.scan_and_save(host_id),
            TimeBarAction::Save => {
                let scope = SnapshotScope::only(Resource::Disk);
                self.save_snap_modal = self.save_snapshot_modal(host_id, &scope);
                return;
            }
            TimeBarAction::Rename { id, label } => WorkerCommand::RenameSnapshot { id, label },
            TimeBarAction::TogglePin(id) => WorkerCommand::TogglePinSnapshot { id },
            TimeBarAction::Delete(id) => WorkerCommand::DeleteSnapshot { id },
        };
        let _ = self.worker.tx.send(command);
    }

    fn scan_and_save(&mut self, host_id: &HostId) {
        let last = scans_of(&self.change.snapshots, host_id).pop();
        let folder = last.map(|scan| scan.root_path.clone());
        let folder = folder.unwrap_or_else(|| self.browse_start(host_id));
        self.show_time(host_id, ShownTime::Now);
        self.save_after_scan = Some(host_id.clone());
        self.start_scan(host_id, &folder);
    }
}

fn now_ms() -> i64 {
    chrono::Local::now().timestamp_millis()
}

fn scans_of<'a>(snapshots: &'a [SnapshotMeta], host_id: &HostId) -> Vec<&'a SnapshotMeta> {
    let scans = snapshots.iter();
    let mut scans: Vec<_> = scans
        .filter(|meta| &meta.host_id == host_id && meta.includes(Resource::Disk))
        .collect();
    scans.sort_by_key(|meta| meta.created_at_ms);
    scans
}

use super::HeftApp;
use crate::activity_bar::ActivityBar;
use crate::state::PaneState;
use crate::views::activity_bar::ActivityBarView;
use eframe::egui;
use heft_application::{StretchUse, WorkerCommand};
use heft_core::{HostId, Resource};
use heft_ui::Theme;
use std::ops::Range;

impl HeftApp {
    pub(super) fn activity_bar_at(&mut self, host_id: &HostId) -> &mut ActivityBar {
        self.activity_bars.entry(host_id.clone()).or_default()
    }

    pub(super) fn receive_stretch(
        &mut self,
        host_id: &HostId,
        during: Range<i64>,
        used: StretchUse,
    ) {
        if let (Some(bar), Some(host)) =
            (self.activity_bars.get_mut(host_id), self.hosts.get(host_id))
        {
            bar.receive_stretch(&during, used, &host.telemetry_history);
        }
    }

    pub(super) fn poll_usual(&mut self, hosts: &[HostId]) {
        let now_ms = chrono::Local::now().timestamp_millis();
        for host_id in hosts {
            let host = self.hosts.get(host_id);
            if host.is_none_or(|host| host.telemetry_history.is_empty()) {
                continue;
            }
            if let Some(span) = self.activity_bar_at(host_id).usual_to_read(now_ms) {
                let _ = self.worker.tx.send(WorkerCommand::ReadActivity {
                    host_id: host_id.clone(),
                    shown: span.from..span.to,
                });
            }
        }
    }

    fn poll_activity_bar(&mut self, host_id: &HostId) {
        let now_ms = chrono::Local::now().timestamp_millis();
        let bar = self.activity_bar_at(host_id);
        let history = bar.history_to_read(now_ms);
        let stretch = bar.stretch_to_read();
        let history = history.map(|span| WorkerCommand::ReadActivity {
            host_id: host_id.clone(),
            shown: span.from..span.to,
        });
        let stretch = stretch.map(|span| WorkerCommand::ReadStretch {
            host_id: host_id.clone(),
            during: span.from..span.to,
        });
        for command in history.into_iter().chain(stretch) {
            let _ = self.worker.tx.send(command);
        }
    }

    pub(super) fn render_activity_bar(
        &mut self,
        ui: &mut egui::Ui,
        pane: &mut PaneState,
        host_id: &HostId,
        resource: Resource,
        theme: &Theme,
    ) {
        self.poll_activity_bar(host_id);
        let mut averaging = self.settings.activity_averaging;
        let (Some(bar), Some(host)) =
            (self.activity_bars.get_mut(host_id), self.hosts.get(host_id))
        else {
            return;
        };
        let live = &host.telemetry_history;
        if let Some(now) = live.latest() {
            let view = ActivityBarView {
                resource,
                live,
                now,
                now_ms: chrono::Local::now().timestamp_millis(),
            };
            view.show(ui, bar, &mut averaging, theme);
        }
        pane.shown_use = bar.shown_use(live, averaging);
        if averaging != self.settings.activity_averaging {
            self.settings.activity_averaging = averaging;
            self.persist_settings();
        }
    }
}

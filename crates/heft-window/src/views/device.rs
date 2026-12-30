use super::dashboard::Heading;
use super::readings::{Range, Series, Timeline, fact_columns, waiting_for_readings};
use crate::state::{HostRuntimeState, ResourceTab};
use egui::{CursorIcon, ScrollArea, Ui};
use heft_core::Resource;
use heft_core::resources::{TelemetryHistory, TelemetrySnapshot};
use heft_ui::meters::Panel;
use heft_ui::readings::{
    Fact, battery_facts, gpu_facts, gpu_headline, low_battery, resource_color,
};
use heft_ui::{Theme, badge, card, dim_note, host_page_header, tr, with_alpha};

const CHART_HEIGHT: f32 = 180.0;

pub(super) struct Device {
    pub tab: ResourceTab,
    pub heading: Heading<'static>,
    pub facts: Vec<Fact>,
    timeline: Option<Timeline>,
}

impl Device {
    pub fn gpu(sample: &TelemetrySnapshot, theme: &Theme) -> Option<Self> {
        let hardware = &sample.hardware;
        let panel = Panel::Gpu;
        let series = Series {
            color: resource_color(Resource::Memory, theme),
            live: |sample| sample.hardware.gpu_pct,
            minute: |minute| minute.gpu,
        };
        panel.is_reported_by(hardware).then(|| Self {
            tab: panel.into(),
            heading: Heading {
                icon: panel.icon(),
                title: panel.label(),
                value: gpu_headline(hardware),
                alert: None,
                opens: true,
            },
            facts: gpu_facts(sample),
            timeline: hardware.gpu_pct.map(|_| Timeline::percent(series)),
        })
    }

    pub fn battery(sample: &TelemetrySnapshot, alert_pct: u8, theme: &Theme) -> Option<Self> {
        let hardware = &sample.hardware;
        let panel = Panel::Battery;
        let level = hardware.battery_pct;
        let value = level.map(|level| format!(tr!(activity_whole_pct_fmt), level));
        let series = Series {
            color: theme.ok,
            live: |sample| sample.hardware.battery_pct.map(f32::from),
            minute: |minute| minute.battery,
        };
        panel.is_reported_by(hardware).then(|| Self {
            tab: panel.into(),
            heading: Heading {
                icon: panel.icon(),
                title: level.map_or(tr!(dashboard_devices), |_| panel.label()),
                value: value.unwrap_or_default(),
                alert: low_battery(hardware, alert_pct).then_some(theme.warn),
                opens: true,
            },
            facts: battery_facts(sample, alert_pct),
            timeline: level.map(|_| Timeline::percent(series)),
        })
    }

    pub fn chart(
        &self,
        ui: &mut Ui,
        height: f32,
        history: &TelemetryHistory,
        range: Range,
        theme: &Theme,
    ) -> bool {
        self.timeline.as_ref().is_some_and(|timeline| {
            let clicked = timeline.show(ui, height, history, range, theme);
            ui.add_space(4.0);
            clicked
        })
    }
}

pub fn render_device_page(
    ui: &mut Ui,
    tab: ResourceTab,
    host: &HostRuntimeState,
    battery_alert_pct: u8,
    theme: &Theme,
) -> bool {
    let history = &host.telemetry_history;
    let latest = history.latest();
    let (panel, device) = if tab == ResourceTab::Gpu {
        (Panel::Gpu, latest.and_then(|s| Device::gpu(s, theme)))
    } else {
        let device = latest.and_then(|s| Device::battery(s, battery_alert_pct, theme));
        (Panel::Battery, device)
    };
    let name = &host.profile.label;
    let heading = device.as_ref().map(|device| &device.heading);
    let title = heading.map_or(tab.label(), |heading| heading.title);
    host_page_header(ui, panel.icon(), name, title, theme, |ui| {
        if let Some(heading) = heading.filter(|heading| !heading.value.is_empty()) {
            let color = heading.alert.unwrap_or(theme.accent);
            badge(ui, &heading.value, with_alpha(color, 0.18), color);
        }
    });
    if latest.is_none() {
        return waiting_for_readings(ui, host, theme);
    }
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let Some(device) = device else {
                return dim_note(ui, tr!(no_readings), theme);
            };
            let range = Range::choose(ui, history, theme);
            card(ui, theme, |ui| {
                ui.set_min_width(ui.available_width());
                device.chart(ui, CHART_HEIGHT, history, range, theme);
                if ui.ui_contains_pointer() {
                    ui.set_cursor_icon(CursorIcon::Default);
                }
                fact_columns(ui, &device.facts, theme);
            });
        });
    false
}

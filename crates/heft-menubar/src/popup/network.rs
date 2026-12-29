use super::parts::{chart_area, detail, history_title, section};
use crate::compact_rate;
use crate::feed::{MachineReadings, MeterPoint};
use egui::{Color32, RichText, Ui};
use heft_core::Resource;
use heft_core::format::format_bytes;
use heft_core::resources::{InterfaceActivity, TelemetrySnapshot};
use heft_ui::readings::resource_color;
use heft_ui::{HistorySeries, Theme, paint_history, tr};

pub(super) fn network_details(
    ui: &mut Ui,
    readings: &MachineReadings,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) {
    let Some(network) = sample.network else {
        let text = RichText::new(tr!(popup_no_network)).size(12.0);
        ui.label(text.color(theme.text_dim));
        interface_details(ui, &sample.hardware.interfaces, theme);
        return;
    };
    section(ui, &history_title(readings), theme);
    let down = compact_rate(network.received_per_sec);
    let received = |p: &MeterPoint| p.received_per_sec as f32;
    let green = resource_color(Resource::Network, theme);
    chart(
        ui,
        readings,
        (tr!(popup_download), &down, green),
        received,
        theme,
    );
    let up = compact_rate(network.sent_per_sec);
    let sent = |p: &MeterPoint| p.sent_per_sec as f32;
    let blue = theme.accent;
    chart(ui, readings, (tr!(popup_upload), &up, blue), sent, theme);
    section(ui, tr!(popup_details), theme);
    let received = format_bytes(network.received_bytes);
    detail(ui, None, tr!(popup_received), &received, theme);
    let sent = format_bytes(network.sent_bytes);
    detail(ui, None, tr!(popup_sent), &sent, theme);
    interface_details(ui, &sample.hardware.interfaces, theme);
}

fn active_interfaces(interfaces: &[InterfaceActivity]) -> Vec<&InterfaceActivity> {
    let in_use = |one: &&InterfaceActivity| {
        [
            one.received_per_sec,
            one.sent_per_sec,
            one.errors,
            one.dropped.unwrap_or_default(),
        ]
        .iter()
        .any(|amount| *amount > 0)
    };
    interfaces.iter().filter(in_use).collect()
}

fn interface_details(ui: &mut Ui, interfaces: &[InterfaceActivity], theme: &Theme) {
    let active = active_interfaces(interfaces);
    if !active.is_empty() {
        section(ui, tr!(activity_interfaces), theme);
    }
    for interface in active {
        let down = compact_rate(interface.received_per_sec);
        let up = compact_rate(interface.sent_per_sec);
        let traffic = format!(tr!(network_down_up_fmt), down = down, up = up);
        detail(ui, None, &interface.name, &traffic, theme);
        if interface.errors > 0 || interface.dropped.is_some_and(|v| v > 0) {
            let counts = match interface.dropped {
                Some(dropped) => format!(tr!(activity_fault_counts_fmt), interface.errors, dropped),
                None => format!(tr!(activity_errors_fmt), interface.errors),
            };
            let label = format!(tr!(activity_faults_fmt), interface.name);
            detail(ui, Some(theme.warn), &label, &counts, theme);
        }
    }
}

fn chart(
    ui: &mut Ui,
    readings: &MachineReadings,
    (title, now, color): (&str, &str, Color32),
    value: impl Fn(&MeterPoint) -> f32,
    theme: &Theme,
) {
    let values: Vec<f32> = readings.points.iter().map(value).collect();
    let highest = values.iter().copied().fold(0.0_f32, f32::max);
    detail(ui, Some(color), title, now, theme);
    let area = chart_area(ui, 46.0);
    let series = HistorySeries {
        values: &values,
        max_val: highest * 1.15,
        color,
    };
    paint_history(ui.painter(), area, &series, theme);
}

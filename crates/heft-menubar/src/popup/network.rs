use super::parts::detail;
use crate::compact_rate;
use crate::feed::{MachineReadings, MeterPoint};
use egui::{RichText, Ui};
use heft_core::format::format_bytes;
use heft_core::resources::TelemetrySnapshot;
use heft_ui::{Sparkline, Theme, paint_sparkline_area, tr};

pub(super) fn network_details(
    ui: &mut Ui,
    readings: &MachineReadings,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) {
    let Some(network) = sample.network else {
        let text = RichText::new(tr!(popup_no_network)).size(12.0);
        ui.label(text.color(theme.text_dim));
        return;
    };
    let down = compact_rate(network.received_per_sec);
    let received = |p: &MeterPoint| p.received_per_sec as f32;
    chart(ui, readings, tr!(popup_download), &down, received, theme);
    let up = compact_rate(network.sent_per_sec);
    let sent = |p: &MeterPoint| p.sent_per_sec as f32;
    chart(ui, readings, tr!(popup_upload), &up, sent, theme);
    let received = format_bytes(network.received_bytes);
    detail(ui, None, tr!(popup_received), &received, theme);
    let sent = format_bytes(network.sent_bytes);
    detail(ui, None, tr!(popup_sent), &sent, theme);
}

fn chart(
    ui: &mut Ui,
    readings: &MachineReadings,
    title: &str,
    now: &str,
    value: impl Fn(&MeterPoint) -> f32,
    theme: &Theme,
) {
    let values: Vec<f32> = readings.points.iter().map(value).collect();
    let highest = values.iter().copied().fold(0.0_f32, f32::max);
    let chart = Sparkline {
        values: &values,
        max_val: highest * 1.15,
        line_color: theme.accent,
        title,
        current_label: now,
        scrubbed_idx: None,
        height: 56.0,
    };
    paint_sparkline_area(ui, chart, theme);
}

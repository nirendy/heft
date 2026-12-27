use super::parts::{
    Marker, Metric, chart_area, detail, overview, percent_history, precise_bytes, section,
};
use crate::feed::MachineReadings;
use egui::Ui;
use heft_core::Resource;
use heft_core::resources::TelemetrySnapshot;
use heft_ui::readings::{memory_parts, pressure_text, resource_color};
use heft_ui::{IconKind, Segment, Theme, paint_segmented_bar, tr};

pub(super) fn memory_details(
    ui: &mut Ui,
    readings: &MachineReadings,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) {
    let memory = &sample.memory;
    let parts = memory_parts(sample, theme);
    let total = memory.total_bytes.max(1) as f64;
    let segments: Vec<_> = parts
        .iter()
        .map(|part| Segment {
            share: (part.amount as f64 / total) as f32,
            color: part.color,
        })
        .collect();
    let metric = |kind, value, caption| Metric {
        marker: Marker::Icon(kind, theme.text_dim),
        value,
        caption,
    };
    let used = precise_bytes(memory.used_bytes);
    let mut metrics = vec![metric(IconKind::Memory, used, tr!(popup_usage))];
    if let Some(pressure) = pressure_text(sample) {
        metrics.push(metric(IconKind::Pulse, pressure, tr!(popup_pressure)));
    }
    let swap = precise_bytes(memory.swap_used);
    metrics.push(metric(IconKind::Swap, swap, tr!(popup_swap)));
    let name = Resource::Memory.label();
    overview(ui, name, memory.used_pct(), &segments, &metrics, theme);

    let color = resource_color(Resource::Memory, theme);
    percent_history(ui, readings, 60.0, |point| point.memory_pct, color, theme);

    section(ui, tr!(popup_details), theme);
    let of = |used, total| format!(tr!(popup_of_fmt), precise_bytes(used), precise_bytes(total));
    if parts.len() > 1 {
        let used = of(memory.used_bytes, memory.total_bytes);
        detail(ui, None, tr!(popup_used), &used, theme);
    }
    let bar = chart_area(ui, 9.0);
    paint_segmented_bar(ui.painter(), bar, &segments, theme);
    for part in parts {
        let bytes = precise_bytes(part.amount);
        detail(ui, Some(part.color), part.label, &bytes, theme);
    }
    let free = precise_bytes(memory.total_bytes.saturating_sub(memory.used_bytes));
    detail(ui, Some(theme.neutral), tr!(popup_free), &free, theme);
    if memory.swap_total > 0 {
        let swap = of(memory.swap_used, memory.swap_total);
        detail(ui, None, tr!(popup_swap), &swap, theme);
    }
}

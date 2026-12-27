use super::parts::{
    Marker, Metric, chart_area, detail, overview, percent_history, precise_bytes, section,
};
use crate::feed::MachineReadings;
use egui::{Color32, Ui};
use heft_core::Resource;
use heft_core::resources::{MemoryPressure, TelemetrySnapshot};
use heft_ui::{IconKind, Segment, Theme, paint_segmented_bar, tr};

fn parts_of_used(sample: &TelemetrySnapshot, theme: &Theme) -> Vec<(&'static str, u64, Color32)> {
    let used = sample.memory.used_bytes;
    let details = &sample.details;
    let Some((wired, compressed)) = details.wired_bytes.zip(details.compressed_bytes) else {
        return vec![(tr!(popup_used), used, theme.accent)];
    };
    let app = used.saturating_sub(wired).saturating_sub(compressed);
    vec![
        (tr!(popup_app_memory), app, theme.accent),
        (tr!(popup_wired), wired, theme.warn),
        (tr!(popup_compressed), compressed, theme.danger),
    ]
}

fn pressure_text(sample: &TelemetrySnapshot) -> Option<String> {
    let level = match sample.memory.pressure? {
        MemoryPressure::Normal => tr!(popup_pressure_normal),
        MemoryPressure::Warning => tr!(popup_pressure_warning),
        MemoryPressure::Critical => tr!(popup_pressure_critical),
    };
    let free = sample.details.memory_free_pct.filter(|free| *free <= 100);
    Some(match free {
        Some(free) => format!(tr!(popup_pressure_fmt), level = level, pct = 100 - free),
        None => level.to_owned(),
    })
}

pub(super) fn memory_details(
    ui: &mut Ui,
    readings: &MachineReadings,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) {
    let memory = &sample.memory;
    let parts = parts_of_used(sample, theme);
    let total = memory.total_bytes.max(1) as f64;
    let segments: Vec<_> = parts
        .iter()
        .map(|(_, bytes, color)| Segment {
            share: (*bytes as f64 / total) as f32,
            color: *color,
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

    percent_history(ui, readings, 60.0, |point| point.memory_pct, theme);

    section(ui, tr!(popup_details), theme);
    let of = |used, total| format!(tr!(popup_of_fmt), precise_bytes(used), precise_bytes(total));
    if parts.len() > 1 {
        let used = of(memory.used_bytes, memory.total_bytes);
        detail(ui, None, tr!(popup_used), &used, theme);
    }
    let bar = chart_area(ui, 9.0);
    paint_segmented_bar(ui.painter(), bar, &segments, theme);
    for (label, bytes, color) in parts {
        detail(ui, Some(color), label, &precise_bytes(bytes), theme);
    }
    let free = precise_bytes(memory.total_bytes.saturating_sub(memory.used_bytes));
    detail(ui, Some(theme.neutral), tr!(popup_free), &free, theme);
    if memory.swap_total > 0 {
        let swap = of(memory.swap_used, memory.swap_total);
        detail(ui, None, tr!(popup_swap), &swap, theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn used_memory_is_divided_only_when_every_part_is_known() {
        let theme = heft_ui::theme_for(heft_ui::ThemeKind::Obsidian);
        let mut sample = TelemetrySnapshot::default();
        sample.memory.used_bytes = 100;
        sample.details.wired_bytes = Some(30);
        let bytes = |sample: &TelemetrySnapshot| -> Vec<u64> {
            let parts = parts_of_used(sample, &theme);
            parts.iter().map(|part| part.1).collect()
        };
        assert_eq!(bytes(&sample), [100]);
        sample.details.compressed_bytes = Some(50);
        assert_eq!(bytes(&sample), [20, 30, 50]);
    }
}

use super::parts::{
    Marker, Metric, chart_area, detail, overview, percent, percent_history, section,
};
use crate::feed::MachineReadings;
use egui::{Align2, FontId, Pos2, Ui};
use heft_core::Resource;
use heft_core::format::format_bytes;
use heft_core::resources::{HardwareSnapshot, TelemetrySnapshot};
use heft_ui::readings::{cpu_parts, uptime_text};
use heft_ui::{IconKind, Segment, Theme, load_color, paint_columns, semibold, tr};

fn average(cores: &[f32]) -> f32 {
    cores.iter().sum::<f32>() / cores.len().max(1) as f32
}

fn core_groups(sample: &TelemetrySnapshot) -> Option<(&[f32], &[f32])> {
    let efficiency = sample.details.efficiency_cores?;
    let groups = sample.cpu.per_core_pct.split_at_checked(efficiency)?;
    (!groups.0.is_empty() && !groups.1.is_empty()).then_some(groups)
}

pub(super) fn cpu_details(
    ui: &mut Ui,
    readings: &MachineReadings,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) {
    let (cpu, details) = (&sample.cpu, &sample.details);
    let parts = cpu_parts(sample, theme);
    let segments: Vec<_> = parts
        .iter()
        .map(|part| Segment {
            share: part.amount / 100.0,
            color: part.color,
        })
        .collect();
    let icon = |kind| Marker::Icon(kind, theme.text_dim);
    let temperature = details.chip_celsius.map(|celsius| Metric {
        marker: icon(IconKind::Thermometer),
        value: format!(tr!(popup_temperature_fmt), celsius),
        caption: tr!(popup_chip),
    });
    let frequency = details.frequency_mhz.map(|mhz| Metric {
        marker: icon(IconKind::Pulse),
        value: format!(tr!(popup_frequency_fmt), mhz as f64 / 1000.0),
        caption: tr!(popup_frequency),
    });
    let uptime = details.uptime_secs.map(|seconds| Metric {
        marker: icon(IconKind::Clock),
        value: uptime_text(seconds),
        caption: tr!(popup_uptime),
    });
    let busiest = cpu
        .per_core_pct
        .iter()
        .copied()
        .reduce(f32::max)
        .map(|value| Metric {
            marker: icon(IconKind::Cpu),
            value: percent(value),
            caption: tr!(popup_busiest),
        });
    let metrics: Vec<_> = [temperature, frequency.or(busiest), uptime]
        .into_iter()
        .flatten()
        .collect();
    let name = Resource::Cpu.label();
    overview(ui, name, cpu.total_pct, &segments, &metrics, theme);

    percent_history(
        ui,
        readings,
        46.0,
        |point| point.cpu_pct,
        theme.accent,
        theme,
    );
    let groups = core_groups(sample);
    if !cpu.per_core_pct.is_empty() {
        let column = |pct: &f32| (pct / 100.0, load_color(pct / 100.0, theme));
        let columns: Vec<_> = cpu.per_core_pct.iter().map(column).collect();
        let area = chart_area(ui, 28.0);
        paint_columns(ui.painter(), area, &columns, theme);
    }

    section(ui, tr!(popup_details), theme);
    for part in parts {
        detail(
            ui,
            Some(part.color),
            part.label,
            &percent(part.amount),
            theme,
        );
    }
    let idle = percent((100.0 - cpu.total_pct).max(0.0));
    detail(ui, Some(theme.neutral), tr!(popup_idle), &idle, theme);
    if let Some((efficiency, performance)) = groups {
        let title = tr!(popup_efficiency_cores);
        let used = percent(average(efficiency));
        detail(ui, None, title, &used, theme);
        let title = tr!(popup_performance_cores);
        let used = percent(average(performance));
        detail(ui, None, title, &used, theme);
    }

    section(ui, tr!(popup_load), theme);
    average_load(ui, cpu.load_avg, theme);

    let rows = hardware_rows(&sample.hardware);
    if !rows.is_empty() {
        section(ui, tr!(activity_hardware), theme);
    }
    for (label, value) in rows {
        detail(ui, None, label, &value, theme);
    }
}

fn hardware_rows(hardware: &HardwareSnapshot) -> Vec<(&'static str, String)> {
    let count = |amount: usize| amount.to_string();
    [
        (tr!(activity_gpu), hardware.gpu_pct.map(percent)),
        (
            tr!(activity_gpu_memory),
            hardware.gpu_memory_bytes.map(format_bytes),
        ),
        (
            tr!(activity_fan),
            hardware
                .fan_rpm
                .map(|rpm| format!(tr!(activity_rpm_fmt), rpm)),
        ),
        (tr!(processes), hardware.processes.map(count)),
    ]
    .into_iter()
    .filter_map(|(label, value)| Some((label, value?)))
    .collect()
}

fn average_load(ui: &mut Ui, load: [f64; 3], theme: &Theme) {
    let captions = [tr!(popup_load_1), tr!(popup_load_5), tr!(popup_load_15)];
    ui.columns(3, |columns| {
        for ((ui, caption), load) in columns.iter_mut().zip(captions).zip(load) {
            let area = chart_area(ui, 31.0);
            let center = area.center().x;
            ui.painter().text(
                Pos2::new(center, area.top()),
                Align2::CENTER_TOP,
                caption,
                FontId::proportional(10.5),
                theme.text_dim,
            );
            ui.painter().text(
                Pos2::new(center, area.bottom()),
                Align2::CENTER_BOTTOM,
                format!(tr!(popup_load_fmt), load),
                FontId::new(13.5, semibold()),
                theme.text,
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cores_are_grouped_only_when_both_kinds_are_known() {
        let mut sample = TelemetrySnapshot::default();
        sample.cpu.per_core_pct = vec![10.0, 30.0, 80.0];
        assert!(core_groups(&sample).is_none());
        for all_or_none in [0, 3, 9] {
            sample.details.efficiency_cores = Some(all_or_none);
            assert!(core_groups(&sample).is_none());
        }
        sample.details.efficiency_cores = Some(2);
        let (efficiency, performance) = core_groups(&sample).unwrap();
        assert_eq!((average(efficiency), average(performance)), (20.0, 80.0));
    }
}

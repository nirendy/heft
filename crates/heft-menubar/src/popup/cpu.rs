use super::parts::{
    Marker, Metric, chart_area, detail, overview, percent, percent_history, section,
};
use crate::feed::MachineReadings;
use egui::{Align2, FontId, Pos2, Ui};
use heft_core::Resource;
use heft_core::format::format_bytes;
use heft_core::resources::{HardwareSnapshot, TelemetrySnapshot};
use heft_ui::{IconKind, Segment, Theme, paint_columns, semibold, tr};

fn uptime_text(seconds: u64) -> String {
    let minutes = seconds / 60;
    let (days, hours) = (minutes / 1440, minutes / 60 % 24);
    if days > 0 {
        format!(tr!(popup_days_fmt), days, hours)
    } else if hours > 0 {
        format!(tr!(popup_hours_fmt), hours, minutes % 60)
    } else {
        format!(tr!(popup_minutes_fmt), minutes)
    }
}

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
    let split = details.system_pct.zip(details.user_pct);
    let segment = |pct: f32, color| Segment {
        share: pct / 100.0,
        color,
    };
    let segments = match split {
        Some((system, user)) => vec![segment(system, theme.danger), segment(user, theme.accent)],
        None => vec![segment(cpu.total_pct, theme.accent)],
    };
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

    percent_history(ui, readings, 46.0, |point| point.cpu_pct, theme);
    let groups = core_groups(sample);
    let efficiency_cores = groups.map_or(0, |(efficiency, _)| efficiency.len());
    if !cpu.per_core_pct.is_empty() {
        let color = |index| match groups {
            Some(_) if index < efficiency_cores => theme.ok,
            Some(_) => theme.accent2,
            None => theme.accent,
        };
        let cores = cpu.per_core_pct.iter().enumerate();
        let columns: Vec<_> = cores
            .map(|(index, pct)| (pct / 100.0, color(index)))
            .collect();
        let area = chart_area(ui, 28.0);
        paint_columns(ui.painter(), area, &columns, theme);
    }

    section(ui, tr!(popup_details), theme);
    if let Some((system, user)) = split {
        let (red, blue) = (Some(theme.danger), Some(theme.accent));
        detail(ui, red, tr!(popup_system), &percent(system), theme);
        detail(ui, blue, tr!(popup_user), &percent(user), theme);
    }
    let idle = percent((100.0 - cpu.total_pct).max(0.0));
    detail(ui, Some(theme.neutral), tr!(popup_idle), &idle, theme);
    if let Some((efficiency, performance)) = groups {
        let title = tr!(popup_efficiency_cores);
        let used = percent(average(efficiency));
        detail(ui, Some(theme.ok), title, &used, theme);
        let title = tr!(popup_performance_cores);
        let used = percent(average(performance));
        detail(ui, Some(theme.accent2), title, &used, theme);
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
        (
            tr!(activity_battery_power),
            hardware
                .battery_watts
                .map(|watts| format!(tr!(activity_watts_fmt), watts)),
        ),
        (tr!(processes), hardware.processes.map(count)),
        (tr!(activity_running), hardware.running.map(count)),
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
    fn uptime_names_its_two_largest_units() {
        for (seconds, text) in [
            (59, "0m"),
            (3_700, "1h 1m"),
            (86_399, "23h 59m"),
            (273_600, "3d 4h"),
        ] {
            assert_eq!(uptime_text(seconds), text);
        }
    }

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

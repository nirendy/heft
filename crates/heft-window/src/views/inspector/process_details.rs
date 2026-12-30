use egui::{Align, Label, Layout, RichText, Sense, Ui, Vec2};
use heft_core::AmountUnit;
use heft_core::format::format_pct;
use heft_core::resources::{ProcessInfo, TelemetryHistory, TelemetrySnapshot};
use heft_ui::{HistorySeries, Theme, chart_title, paint_framed_history, tr};

const CPU_SAMPLES: usize = 60;
const CPU_CHART_HEIGHT: f32 = 36.0;

fn running_for(process: &ProcessInfo, sample: &TelemetrySnapshot) -> Option<String> {
    let started = process.start_time?.get();
    let sampled = u64::try_from(sample.timestamp_ms).ok()? / 1000;
    let minutes = sampled.checked_sub(started)? / 60;
    let (days, hours) = (minutes / 1440, minutes / 60);
    Some(if days > 0 {
        format!(tr!(popup_days_fmt), days, hours % 24)
    } else if hours > 0 {
        format!(tr!(popup_hours_fmt), hours, minutes % 60)
    } else if minutes > 0 {
        format!(tr!(popup_minutes_fmt), minutes)
    } else {
        tr!(process_under_a_minute).to_owned()
    })
}

fn parent(process: &ProcessInfo, sample: &TelemetrySnapshot) -> Option<String> {
    let ppid = process.ppid.filter(|ppid| *ppid != 0)?;
    let found = sample.processes.iter().find(|candidate| {
        let started_later = candidate
            .start_time
            .zip(process.start_time)
            .is_some_and(|(parent, child)| parent > child);
        candidate.pid == ppid && !started_later
    });
    Some(match found {
        Some(parent) => format!(tr!(pid_fmt), parent.name, ppid),
        None => format!(tr!(process_parent_pid_fmt), ppid),
    })
}

fn facts(process: &ProcessInfo, sample: &TelemetrySnapshot) -> Vec<(&'static str, String)> {
    let disk = process.disk_bytes_per_sec.map_or_else(
        || tr!(unavailable).to_owned(),
        |bytes| AmountUnit::BytesPerSecond.format(bytes),
    );
    let status = (!process.status.is_empty()).then(|| process.status.clone());
    [
        (tr!(process_parent), parent(process, sample)),
        (tr!(process_running_for), running_for(process, sample)),
        (tr!(process_status), status),
        (tr!(activity_disk), Some(disk)),
    ]
    .into_iter()
    .filter_map(|(label, value)| Some((label, value?)))
    .collect()
}

fn cpu_history(
    process: &ProcessInfo,
    sample: &TelemetrySnapshot,
    history: &TelemetryHistory,
) -> Vec<f32> {
    let Some(started) = process.start_time else {
        return Vec::new();
    };
    let mut values: Vec<f32> = history
        .iter()
        .rev()
        .filter(|earlier| earlier.timestamp_ms < sample.timestamp_ms)
        .take(CPU_SAMPLES - 1)
        .take_while(|earlier| earlier.timestamp_ms / 1000 >= started.get() as i64)
        .filter_map(|earlier| {
            earlier
                .processes
                .iter()
                .find(|p| p.pid == process.pid && p.start_time == Some(started))
        })
        .map(|earlier| earlier.cpu_pct)
        .collect();
    values.reverse();
    values.push(process.cpu_pct);
    values
}

pub(super) fn render_process_details(
    ui: &mut Ui,
    process: &ProcessInfo,
    sample: &TelemetrySnapshot,
    history: &TelemetryHistory,
    theme: &Theme,
) {
    ui.add_space(4.0);
    for (label, value) in facts(process, sample) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).size(11.5).color(theme.text_dim));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let value = RichText::new(value).size(11.5).color(theme.text);
                ui.add(Label::new(value).truncate());
            });
        });
    }
    let values = cpu_history(process, sample, history);
    if values.len() >= 2 {
        let peak = values.iter().copied().fold(0.0, f32::max);
        ui.add_space(4.0);
        let label = format!(tr!(process_cpu_peak_fmt), format_pct(peak));
        chart_title(ui, tr!(cpu), &label, theme.accent, theme);
        let size = Vec2::new(ui.available_width(), CPU_CHART_HEIGHT);
        let (area, _) = ui.allocate_exact_size(size, Sense::hover());
        let series = HistorySeries {
            values: &values,
            max_val: peak.max(100.0),
            color: theme.accent,
        };
        paint_framed_history(ui.painter(), area, &series, theme);
    }
    ui.add_space(4.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU64;

    fn process(pid: u32, started: u64, cpu_pct: f32) -> ProcessInfo {
        ProcessInfo {
            disk_bytes_per_sec: None,
            start_time: NonZeroU64::new(started),
            pid,
            ppid: Some(7),
            name: format!("process-{pid}"),
            exe: None,
            cwd: None,
            cpu_pct,
            rss_bytes: 0,
            footprint_bytes: None,
            status: String::new(),
            user: None,
            network: None,
            serves_app: None,
        }
    }

    fn sample(seconds: i64, processes: Vec<ProcessInfo>) -> TelemetrySnapshot {
        TelemetrySnapshot {
            timestamp_ms: seconds * 1000,
            processes,
            ..Default::default()
        }
    }

    #[test]
    fn parent_name_is_not_taken_from_a_reused_pid() {
        let child = process(9, 100, 0.0);
        let named = parent(&child, &sample(200, vec![process(7, 50, 0.0)])).unwrap();
        assert!(named.contains("process-7"));
        let reused = parent(&child, &sample(200, vec![process(7, 150, 0.0)])).unwrap();
        assert!(reused.contains('7') && !reused.contains("process-7"));
        let mut root = child;
        root.ppid = Some(0);
        assert_eq!(parent(&root, &sample(200, vec![])), None);
    }

    #[test]
    fn cpu_history_needs_a_known_start_time_and_stays_short() {
        let mut history = TelemetryHistory::new(100);
        for second in 0..100 {
            history.push(sample(200 + second, vec![process(9, 100, second as f32)]));
        }
        let latest = history.latest().unwrap();
        let values = cpu_history(&latest.processes[0], latest, &history);
        assert_eq!(values.len(), CPU_SAMPLES);
        assert_eq!(values.last(), Some(&99.0));
        assert!(cpu_history(&process(9, 0, 1.0), latest, &history).is_empty());
    }
}

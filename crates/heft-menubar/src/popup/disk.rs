use super::parts::{Marker, Metric, chart_area, detail, history_title, overview, section};
use crate::feed::MachineReadings;
use crate::{compact_rate, main_volume};
use egui::{Align2, FontId, Ui};
use heft_core::format::format_bytes;
use heft_core::resources::{DiskActivity, DiskVolumeInfo, TelemetrySnapshot};
use heft_ui::{
    HistorySeries, IconKind, Segment, Theme, capacity_meter, paint_mirrored_history, tr,
};

pub(super) fn disk_details(
    ui: &mut Ui,
    readings: &MachineReadings,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) {
    let activity = sample.details.disk;
    let main = main_volume(sample);
    if let Some(volume) = main {
        volume_overview(ui, volume, activity, theme);
        let font = FontId::proportional(12.0);
        let name = heft_ui::truncate_text(ui.painter(), &volume.name, &font, 172.0);
        detail(ui, None, &name, &format_bytes(volume.total_bytes), theme);
    }
    if activity.is_some() {
        section(ui, &history_title(readings), theme);
        activity_history(ui, readings, theme);
    }
    let celsius = sample.details.storage_celsius;
    if activity.is_some() || celsius.is_some() {
        section(ui, tr!(popup_host_disk), theme);
    }
    if let Some(activity) = activity {
        let read = format_bytes(activity.read_bytes);
        detail(ui, None, tr!(popup_total_read), &read, theme);
        let written = format_bytes(activity.written_bytes);
        detail(ui, None, tr!(popup_total_written), &written, theme);
    }
    if let Some(celsius) = celsius {
        let text = format!(tr!(popup_temperature_fmt), celsius);
        detail(ui, None, tr!(popup_storage), &text, theme);
    }
    let others = &distinct_volumes(sample)[usize::from(main.is_some())..];
    if !others.is_empty() {
        section(ui, tr!(popup_volumes), theme);
    }
    for volume in others {
        let (used, total) = (volume.occupied_bytes(), volume.total_bytes);
        capacity_meter(ui, used, total, 0, &volume.name, theme);
    }
}

fn volume_overview(
    ui: &mut Ui,
    volume: &DiskVolumeInfo,
    activity: Option<DiskActivity>,
    theme: &Theme,
) {
    let used = Segment {
        share: volume.used_pct() / 100.0,
        color: theme.accent,
    };
    let metric = |marker, value, caption| Metric {
        marker,
        value,
        caption,
    };
    let free = format_bytes(volume.available_bytes);
    let mut metrics = vec![
        metric(Marker::Swatch(theme.neutral), free, tr!(popup_free)),
        metric(
            Marker::Swatch(theme.accent),
            format_bytes(volume.used_bytes),
            tr!(popup_used),
        ),
    ];
    if let Some(activity) = activity {
        let write = Marker::Icon(IconKind::ArrowUp, theme.danger);
        let written = compact_rate(activity.written_per_sec);
        metrics.push(metric(write, written, tr!(popup_write)));
        let read = Marker::Icon(IconKind::ArrowDown, theme.accent);
        let rate = compact_rate(activity.read_per_sec);
        metrics.push(metric(read, rate, tr!(popup_read)));
    }
    overview(
        ui,
        &volume.name,
        volume.used_pct(),
        &[used],
        &metrics,
        theme,
    );
}

fn activity_history(ui: &mut Ui, readings: &MachineReadings, theme: &Theme) {
    let rates = |pick: fn(DiskActivity) -> u64| -> Vec<u64> {
        let points = readings.points.iter();
        points.filter_map(|point| point.disk.map(pick)).collect()
    };
    let area = chart_area(ui, 78.0);
    let written = rates(|activity| activity.written_per_sec);
    let read = rates(|activity| activity.read_per_sec);
    let highest = |rates: &[u64]| rates.iter().copied().max().unwrap_or(0);
    let heights = [&written, &read]
        .map(|rates| -> Vec<f32> { rates.iter().map(|rate| *rate as f32).collect() });
    let series = |values, rates, color| HistorySeries {
        values,
        max_val: highest(rates) as f32,
        color,
    };
    let above = series(&heights[0], &written, theme.danger);
    let below = series(&heights[1], &read, theme.accent);
    paint_mirrored_history(ui.painter(), area, &above, &below, theme);
    if written.len() < 2 {
        return;
    }
    for (corner, align, rates) in [
        (area.left_top(), Align2::LEFT_TOP, &written),
        (area.left_bottom(), Align2::LEFT_BOTTOM, &read),
    ] {
        let peak = compact_rate(highest(rates));
        let font = FontId::proportional(10.5);
        let galley = ui.painter().layout_no_wrap(peak, font, theme.text);
        let bounds = align.anchor_size(corner, galley.size());
        ui.painter()
            .rect_filled(bounds.expand(1.0), 2.0, theme.bg_top);
        ui.painter().galley(bounds.min, galley, theme.text);
    }
}

fn distinct_volumes(sample: &TelemetrySnapshot) -> Vec<&DiskVolumeInfo> {
    let mut distinct: Vec<&DiskVolumeInfo> = Vec::new();
    for volume in main_volume(sample).into_iter().chain(&sample.volumes) {
        let same = |seen: &&DiskVolumeInfo| {
            seen.name == volume.name && seen.total_bytes == volume.total_bytes
        };
        if !distinct.iter().any(same) {
            distinct.push(volume);
        }
    }
    distinct
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::popup::tests::{sample, volume};

    #[test]
    fn a_disk_seen_through_two_mounts_is_listed_once() {
        let mut sample = sample();
        let mut twin = volume("System", "/twin");
        twin.available_bytes /= 2;
        let other = volume("Backup", "/backup");
        sample.volumes.extend([twin, other]);
        let names: Vec<_> = distinct_volumes(&sample)
            .iter()
            .map(|v| v.mount_point.as_str())
            .collect();
        assert_eq!(names, ["/", "/backup"]);
    }
}

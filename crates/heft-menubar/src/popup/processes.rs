use super::parts::section;
use crate::compact_rate;
use egui::{Align2, CursorIcon, FontId, Pos2, Rect, Role, Sense, Stroke, Ui, Vec2, WidgetInfo};
use heft_core::Resource;
use heft_core::resources::{ProcessInfo, TelemetrySnapshot};
use heft_ui::{Theme, cr, semibold, tr, truncate_text};
use std::collections::HashMap;

const ROW_HEIGHT: f32 = 19.0;

fn rows_for(meter: Resource) -> usize {
    match meter {
        Resource::Disk => 5,
        Resource::Cpu | Resource::Memory | Resource::Network => 8,
    }
}

fn used_by(process: &ProcessInfo, meter: Resource) -> u64 {
    match meter {
        Resource::Disk => process.disk_bytes_per_sec.unwrap_or(0),
        Resource::Cpu | Resource::Memory | Resource::Network => meter.used_by(process),
    }
}

fn amount_text(amount: u64, meter: Resource) -> String {
    match meter {
        Resource::Disk => compact_rate(amount),
        Resource::Cpu | Resource::Memory | Resource::Network => meter.unit().format(amount),
    }
}

fn is_reported(processes: &[ProcessInfo], meter: Resource) -> bool {
    meter != Resource::Disk
        || processes.is_empty()
        || processes.iter().any(|p| p.disk_bytes_per_sec.is_some())
}

fn heaviest(processes: &[ProcessInfo], meter: Resource) -> Vec<(&str, u64)> {
    let mut totals: HashMap<&str, u64> = HashMap::new();
    for process in processes {
        *totals.entry(process.app_name()).or_default() += used_by(process, meter);
    }
    let mut apps: Vec<_> = totals.into_iter().filter(|(_, used)| *used > 0).collect();
    apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    apps.truncate(rows_for(meter));
    apps
}

pub(super) fn top_processes(
    ui: &mut Ui,
    meter: Resource,
    sample: Option<&TelemetrySnapshot>,
    theme: &Theme,
) -> Option<String> {
    let processes = sample.map_or(&[][..], |sample| &sample.processes);
    if !is_reported(processes, meter) {
        return None;
    }
    section(ui, tr!(popup_top_apps), theme);
    let apps = heaviest(processes, meter);
    let height = ROW_HEIGHT * (rows_for(meter) + 1) as f32;
    let size = Vec2::new(ui.available_width(), height);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    if apps.is_empty() {
        let text = if processes.is_empty() {
            tr!(popup_reading_apps)
        } else {
            tr!(popup_no_apps)
        };
        let font = FontId::proportional(12.0);
        let center = area.center();
        ui.painter()
            .text(center, Align2::CENTER_CENTER, text, font, theme.text_dim);
        return None;
    }
    let row_at = |index: usize| {
        let top = area.top() + ROW_HEIGHT * index as f32;
        Rect::from_min_size(
            Pos2::new(area.left(), top),
            Vec2::new(area.width(), ROW_HEIGHT),
        )
    };
    let titles = row_at(0);
    for (at, align, title) in [
        (
            titles.left_center(),
            Align2::LEFT_CENTER,
            tr!(popup_process),
        ),
        (
            titles.right_center(),
            Align2::RIGHT_CENTER,
            tr!(popup_usage),
        ),
    ] {
        let font = FontId::proportional(11.0);
        ui.painter().text(at, align, title, font, theme.text_dim);
    }
    let mut opened = None;
    for (index, (name, amount)) in apps.into_iter().enumerate() {
        if process_row(ui, row_at(index + 1), name, amount, meter, theme) {
            opened = Some(name.to_owned());
        }
    }
    opened
}

fn process_row(
    ui: &Ui,
    row: Rect,
    name: &str,
    amount: u64,
    meter: Resource,
    theme: &Theme,
) -> bool {
    let value = amount_text(amount, meter);
    let id = ui.scope_id().with(("popup_app", meter, name));
    let response = ui.interact(row, id, Sense::click());
    let spoken = format!(tr!(popup_metric_fmt), name, value);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
    let painter = ui.painter();
    let highlight = row.expand2(Vec2::new(4.0, 0.0));
    if response.hovered() {
        painter.rect_filled(highlight, cr(5.0), theme.surface_hi);
    }
    if response.has_focus() {
        let edge = Stroke::new(1.0_f32, theme.accent);
        painter.rect_stroke(highlight, cr(5.0), edge, egui::StrokeKind::Inside);
    }
    let bold = FontId::new(12.0, semibold());
    let taken = painter.text(
        row.right_center(),
        Align2::RIGHT_CENTER,
        value,
        bold,
        theme.text,
    );
    let font = FontId::proportional(12.0);
    let label = truncate_text(painter, name, &font, taken.left() - row.left() - 12.0);
    painter.text(
        row.left_center(),
        Align2::LEFT_CENTER,
        label,
        font,
        theme.text,
    );
    response
        .on_hover_text(if meter == Resource::Disk {
            tr!(popup_open_cpu)
        } else {
            tr!(popup_open_app)
        })
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::popup::tests::process;

    #[test]
    fn helpers_count_toward_their_app() {
        let processes = [
            process("/Applications/Maps.app/Contents/MacOS/Maps", 4.0, 10),
            process("/Applications/Maps.app/Contents/Helpers/helper", 5.0, 10),
            process("/usr/bin/helper", 8.0, 50),
        ];
        assert_eq!(
            heaviest(&processes, Resource::Cpu),
            [("Maps", 900), ("helper", 800)]
        );
        assert_eq!(heaviest(&processes, Resource::Memory)[0], ("helper", 50));
        assert_eq!(heaviest(&processes, Resource::Disk)[1], ("Maps", 20));
    }

    #[test]
    fn disk_use_that_no_process_reports_is_left_out() {
        let mut silent = process("/usr/bin/helper", 8.0, 50);
        silent.disk_bytes_per_sec = None;
        assert!(!is_reported(&[silent.clone()], Resource::Disk));
        assert!(is_reported(&[silent], Resource::Cpu));
        assert!(is_reported(&[], Resource::Disk));
    }
}

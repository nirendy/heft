use super::PopupAction;
use crate::compact_rate;
use egui::{
    Align2, Color32, CursorIcon, FontId, Pos2, Rect, Role, Sense, Stroke, Ui, Vec2, WidgetInfo,
};
use heft_core::Resource;
use heft_core::resources::{ProcessInfo, TelemetrySnapshot};
use heft_ui::{Theme, cr, semibold, tr, truncate_text, with_alpha};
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

pub(super) fn row_height() -> f32 {
    ROW_HEIGHT
}

pub(super) struct Row<'a> {
    pub name: &'a str,
    pub value: String,
    pub hint: &'a str,
    pub share: Option<(f64, Color32)>,
}

pub(super) fn message(ui: &Ui, area: Rect, text: &str, theme: &Theme) {
    let font = FontId::proportional(12.0);
    let center = area.center();
    ui.painter()
        .text(center, Align2::CENTER_CENTER, text, font, theme.text_dim);
}

fn row_at(area: Rect, index: usize) -> Rect {
    let top = area.top() + ROW_HEIGHT * index as f32;
    Rect::from_min_size(
        Pos2::new(area.left(), top),
        Vec2::new(area.width(), ROW_HEIGHT),
    )
}

pub(super) fn column_titles(ui: &Ui, area: Rect, name: &str, theme: &Theme) {
    let titles = row_at(area, 0);
    for (at, align, title) in [
        (titles.left_center(), Align2::LEFT_CENTER, name),
        (
            titles.right_center(),
            Align2::RIGHT_CENTER,
            tr!(popup_usage),
        ),
    ] {
        let font = FontId::proportional(11.0);
        ui.painter().text(at, align, title, font, theme.text_dim);
    }
}

pub(super) fn app_rows(
    ui: &mut Ui,
    meter: Resource,
    sample: Option<&TelemetrySnapshot>,
    theme: &Theme,
) -> Option<PopupAction> {
    let processes = sample.map_or(&[][..], |sample| &sample.processes);
    let height = ROW_HEIGHT * (rows_for(meter) + 1) as f32;
    let size = Vec2::new(ui.available_width(), height);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    if !is_reported(processes, meter) {
        message(ui, area, tr!(popup_no_apps), theme);
        return None;
    }
    let apps = heaviest(processes, meter);
    if apps.is_empty() {
        let text = if processes.is_empty() {
            tr!(popup_reading_apps)
        } else {
            tr!(popup_no_apps)
        };
        message(ui, area, text, theme);
        return None;
    }
    column_titles(ui, area, tr!(popup_process), theme);
    let mut opened = None;
    for (index, (name, amount)) in apps.into_iter().enumerate() {
        let row = Row {
            name,
            value: amount_text(amount, meter),
            hint: if meter == Resource::Disk {
                tr!(popup_open_cpu)
            } else {
                tr!(popup_open_app)
            },
            share: None,
        };
        if usage_row(ui, area, index + 1, &row, theme) {
            opened = Some(PopupAction::Open {
                search: Some(name.to_owned()),
                mark: None,
            });
        }
    }
    opened
}

pub(super) fn usage_row(ui: &Ui, area: Rect, index: usize, shown: &Row<'_>, theme: &Theme) -> bool {
    let row = row_at(area, index);
    let id = ui.scope_id().with(("popup_row", shown.name));
    let response = ui.interact(row, id, Sense::click());
    let spoken = format!(tr!(popup_metric_fmt), shown.name, shown.value);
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
    let mut left = row.left();
    if let Some((share, color)) = shown.share {
        let width = highlight.width() * share.clamp(0.0, 1.0) as f32;
        let bar = Rect::from_min_size(highlight.min, Vec2::new(width, ROW_HEIGHT)).shrink(1.0);
        painter.rect_filled(bar, cr(4.0), with_alpha(color, 0.22));
        let dot = Rect::from_center_size(Pos2::new(left + 5.0, row.center().y), Vec2::splat(9.0));
        painter.rect_filled(dot, cr(2.5), color);
        left += 16.0;
    }
    let bold = FontId::new(12.0, semibold());
    let taken = painter.text(
        row.right_center(),
        Align2::RIGHT_CENTER,
        &shown.value,
        bold,
        theme.text,
    );
    let font = FontId::proportional(12.0);
    let label = truncate_text(painter, shown.name, &font, taken.left() - left - 12.0);
    painter.text(
        Pos2::new(left, row.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        theme.text,
    );
    response
        .on_hover_text(shown.hint)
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

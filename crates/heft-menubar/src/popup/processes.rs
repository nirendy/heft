use super::PopupAction;
use crate::compact_rate;
use egui::{Align2, FontId, Pos2, Rect, Sense, Ui, Vec2};
use heft_core::Resource;
use heft_core::resources::{ProcessInfo, TelemetrySnapshot, heaviest_apps};
use heft_ui::{Theme, ValueRow, tr, value_row};

const ROW_HEIGHT: f32 = 19.0;

fn rows_for(meter: Resource) -> usize {
    match meter {
        Resource::Disk => 5,
        Resource::Cpu | Resource::Memory | Resource::Network => 8,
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

pub(super) fn row_height() -> f32 {
    ROW_HEIGHT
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
    let apps = heaviest_apps(processes, meter, rows_for(meter));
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
        let row = ValueRow {
            name,
            value: &amount_text(amount, meter),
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

pub(super) fn usage_row(
    ui: &Ui,
    area: Rect,
    index: usize,
    row: &ValueRow<'_>,
    theme: &Theme,
) -> bool {
    let id = ui.scope_id().with(("popup_row", row.name));
    let response = ui.interact(row_at(area, index), id, Sense::click());
    value_row(ui, response, row, theme)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::popup::tests::process;

    #[test]
    fn disk_use_that_no_process_reports_is_left_out() {
        let mut silent = process("/usr/bin/helper", 8.0, 50);
        silent.disk_bytes_per_sec = None;
        assert!(!is_reported(&[silent.clone()], Resource::Disk));
        assert!(is_reported(&[silent], Resource::Cpu));
        assert!(is_reported(&[], Resource::Disk));
    }
}

use super::parts::section;
use super::processes::{app_rows, message, row_height, usage_row};
use super::{PopupAction, PopupInput};
use egui::{CursorIcon, FontId, Role, Sense, Ui, Vec2, WidgetInfo};
use heft_core::Resource;
use heft_ui::meters::{MarkChoice, MarkTotal};
use heft_ui::{PillStyle, Theme, ValueRow, cr, pill_button, tr};

const CHIP_HEIGHT: f32 = 20.0;
const LENS_ROWS: usize = 8;

pub(super) fn usage_groups(
    ui: &mut Ui,
    input: &PopupInput<'_>,
    meter: Resource,
    theme: &Theme,
) -> Option<PopupAction> {
    let lens = input.lens();
    let title = match lens {
        None => tr!(popup_top_apps).to_owned(),
        Some(lens) if meter == Resource::Disk => {
            format!(tr!(popup_lens_last_scan_fmt), lens)
        }
        Some(lens) => format!(tr!(popup_lens_fmt), lens),
    };
    section(ui, &title, theme);
    let chosen = lens_chips(ui, input, meter, theme);
    let opened = match lens {
        Some(lens) => mark_rows(ui, input, (meter, lens), theme),
        None => app_rows(ui, meter, input.readings.latest.as_deref(), theme),
    };
    chosen.or(opened)
}

fn lens_chips(
    ui: &mut Ui,
    input: &PopupInput<'_>,
    meter: Resource,
    theme: &Theme,
) -> Option<PopupAction> {
    let names = input.lens_names();
    if names.is_empty() {
        return None;
    }
    let lens = input.lens();
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(2.0, 2.0);
        if chip(ui, tr!(popup_apps), lens.is_none(), theme) {
            chosen = Some(PopupAction::GroupBy(meter, None));
        }
        for name in names {
            if chip(ui, &name, lens == Some(&name), theme) {
                chosen = Some(PopupAction::GroupBy(meter, Some(name)));
            }
        }
    });
    chosen
}

fn chip(ui: &mut Ui, label: &str, active: bool, theme: &Theme) -> bool {
    let font = FontId::proportional(11.0);
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, theme.text);
    let size = Vec2::new(text.size().x + 14.0, CHIP_HEIGHT);
    let (area, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, active, label));
    let bright = active || response.hovered();
    if bright {
        ui.painter().rect_filled(area, cr(10.0), theme.surface_hi);
    }
    let color = if bright { theme.text } else { theme.text_dim };
    let at = area.center() - text.size() / 2.0;
    ui.painter()
        .galley_with_override_text_color(at, text, color);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked() && !active
}

fn mark_rows(
    ui: &mut Ui,
    input: &PopupInput<'_>,
    (meter, lens): (Resource, &str),
    theme: &Theme,
) -> Option<PopupAction> {
    let latest = input.readings.latest.as_deref();
    let size = Vec2::new(ui.available_width(), row_height() * LENS_ROWS as f32);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let disk = meter == Resource::Disk;
    let totals = input.lenses?.totals(lens, meter, latest);
    let Some(totals) = totals.filter(|totals| !totals.is_empty()) else {
        if !disk {
            message(ui, area, tr!(popup_reading_apps), theme);
            return None;
        }
        let (above, below) = area.split_top_bottom_at_fraction(0.5);
        message(ui, above, tr!(popup_no_scan), theme);
        let id = ui.scope_id().with("popup_open_disk");
        let place = egui::Align2::CENTER_TOP.align_size_within_rect(Vec2::new(130.0, 26.0), below);
        let open = ui.scope_builder(egui::UiBuilder::new().max_rect(place), |ui| {
            let style = PillStyle::Subtle;
            pill_button(ui, id, tr!(open_heft), false, style, theme).clicked()
        });
        return open.inner.then_some(PopupAction::OPEN);
    };
    let whole: u64 = totals.iter().map(|total| total.amount).sum();
    let mut opened = None;
    for (index, MarkTotal { mark, amount }) in totals.iter().take(LENS_ROWS).enumerate() {
        let name = mark.as_deref().unwrap_or(tr!(unmarked));
        let color = match mark {
            Some(mark) => theme.key_color(mark, 0),
            None => theme.neutral,
        };
        let row = ValueRow {
            name,
            value: &meter.unit().format(*amount),
            hint: tr!(popup_open_mark),
            share: Some((*amount as f64 / whole.max(1) as f64, color)),
        };
        if usage_row(ui, area, index, &row, theme) {
            opened = Some(PopupAction::Open {
                search: None,
                mark: Some(MarkChoice {
                    lens: lens.to_owned(),
                    mark: mark.clone(),
                }),
            });
        }
    }
    opened
}

use crate::buttons::button_info;
use crate::icons::paint_focus;
use crate::theme::{Theme, semibold, with_alpha};
use crate::tr;
use crate::widgets::{cr, truncate_text};
use egui::{
    Align2, Color32, CursorIcon, FontId, Pos2, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui,
    Vec2, WidgetInfo,
};

pub struct ValueRow<'a> {
    pub name: &'a str,
    pub value: &'a str,
    pub hint: &'a str,
    pub share: Option<(f64, Color32)>,
}

pub fn selectable_row(
    ui: &mut Ui,
    height: f32,
    label: &str,
    active: bool,
    theme: &Theme,
) -> Response {
    let size = Vec2::new(ui.available_width().max(120.0), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let is_enabled = ui.is_enabled();
    response.widget_info(|| button_info(is_enabled, active, label));
    let is_lit = response.hovered() || active;
    let hover = ui.ctx().animate_bool_with_time(response.id, is_lit, 0.12);
    let (fill, border) = if active {
        (0.18, with_alpha(theme.accent, 0.45))
    } else {
        (hover * 0.72, Color32::TRANSPARENT)
    };
    let color = if active {
        theme.accent
    } else {
        theme.surface_hi
    };
    let border = Stroke::new(1.0_f32, border);
    let fill = with_alpha(color, fill);
    ui.painter()
        .rect(rect, cr(7.0), fill, border, StrokeKind::Inside);
    paint_focus(ui.painter(), rect, &response, theme);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn value_row(ui: &Ui, response: Response, row: &ValueRow<'_>, theme: &Theme) -> bool {
    let area = response.rect;
    let spoken = format!(tr!(popup_metric_fmt), row.name, row.value);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &spoken));
    let painter = ui.painter();
    let highlight = area.expand2(Vec2::new(4.0, 0.0));
    if response.hovered() {
        painter.rect_filled(highlight, cr(5.0), theme.surface_hi);
    }
    if response.has_focus() {
        let edge = Stroke::new(1.0_f32, theme.accent);
        painter.rect_stroke(highlight, cr(5.0), edge, StrokeKind::Inside);
    }
    let mut left = area.left();
    if let Some((share, color)) = row.share {
        let width = highlight.width() * share.clamp(0.0, 1.0) as f32;
        let bar = Rect::from_min_size(highlight.min, Vec2::new(width, area.height())).shrink(1.0);
        painter.rect_filled(bar, cr(4.0), with_alpha(color, 0.22));
        let dot = Rect::from_center_size(Pos2::new(left + 5.0, area.center().y), Vec2::splat(9.0));
        painter.rect_filled(dot, cr(2.5), color);
        left += 16.0;
    }
    let bold = FontId::new(12.0, semibold());
    let end = area.right_center();
    let taken = painter.text(end, Align2::RIGHT_CENTER, row.value, bold, theme.text);
    let font = FontId::proportional(12.0);
    let name = truncate_text(painter, row.name, &font, taken.left() - left - 12.0);
    let start = Pos2::new(left, area.center().y);
    painter.text(start, Align2::LEFT_CENTER, name, font, theme.text);
    response
        .on_hover_text(row.hint)
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}

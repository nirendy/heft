use crate::icons::{IconKind, paint_icon};
use crate::theme::{Theme, lerp_color, lighten, readable_on, with_alpha};
use crate::widgets::{cr, setting_row};
use egui::containers::menu::MenuConfig;
use egui::{
    Button, Color32, CursorIcon, FontId, Id, PopupCloseBehavior, Pos2, Rect, Response, RichText,
    Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo,
};

pub fn stays_open() -> MenuConfig {
    MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside)
}

pub const PILL_HEIGHT: f32 = 26.0;
const PADDING: f32 = 10.0;
const ICON: f32 = 14.0;
const ICON_GAP: f32 = 6.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PillStyle {
    Primary,
    Danger,
    Subtle,
    Ghost,
}

struct PillColors {
    fill: Color32,
    border: Color32,
    text: Color32,
    icon: Color32,
}

impl PillStyle {
    fn colors(self, active: bool, hover: f32, theme: &Theme) -> PillColors {
        let solid = |fill: Color32| {
            let text = readable_on(fill);
            let shift = if text == Color32::WHITE { -0.06 } else { 0.08 };
            PillColors {
                fill: lerp_color(fill, lighten(fill, shift), hover),
                border: Color32::TRANSPARENT,
                text,
                icon: text,
            }
        };
        if active {
            return PillColors {
                fill: with_alpha(theme.accent, 0.24 + 0.10 * hover),
                border: theme.accent,
                text: theme.text,
                icon: theme.accent,
            };
        }
        match self {
            Self::Primary => solid(theme.accent),
            Self::Danger => solid(theme.danger),
            Self::Subtle => PillColors {
                fill: with_alpha(theme.surface_hi, 0.65 + 0.35 * hover),
                border: lerp_color(theme.stroke, theme.accent, hover * 0.6),
                text: theme.text,
                icon: theme.text,
            },
            Self::Ghost => {
                let text = lerp_color(theme.text_dim, theme.text, hover);
                PillColors {
                    fill: with_alpha(theme.surface_hi, hover),
                    border: Color32::TRANSPARENT,
                    text,
                    icon: text,
                }
            }
        }
    }
}

pub fn pill_button(
    ui: &mut Ui,
    id: Id,
    label: &str,
    active: bool,
    style: PillStyle,
    theme: &Theme,
) -> Response {
    pill(ui, id, None, label, active, style, theme)
}

pub fn icon_pill_button(
    ui: &mut Ui,
    id: Id,
    kind: IconKind,
    label: &str,
    active: bool,
    style: PillStyle,
    theme: &Theme,
) -> Response {
    pill(ui, id, Some(kind), label, active, style, theme)
}

pub fn pill_choice<'a, T: Copy + PartialEq>(
    ui: &mut Ui,
    chosen: &mut T,
    options: impl IntoIterator<Item = (T, Option<IconKind>, &'a str)>,
    style: PillStyle,
    theme: &Theme,
) -> bool {
    let before = *chosen;
    for (value, icon, label) in options {
        let id = ui.scope_id().with(("pill_choice", label));
        if pill(ui, id, icon, label, before == value, style, theme).clicked() {
            *chosen = value;
        }
    }
    *chosen != before
}

pub fn chip_button(ui: &mut Ui, label: &str, color: Color32, theme: &Theme) -> Response {
    let text = RichText::new(label).size(12.0).color(theme.text);
    ui.add(
        Button::new(text)
            .fill(with_alpha(color, 0.24))
            .corner_radius(cr(12.0)),
    )
}

pub fn button_info(is_enabled: bool, active: bool, label: &str) -> WidgetInfo {
    if active {
        WidgetInfo::selected(Role::Button, is_enabled, true, label)
    } else {
        WidgetInfo::labeled(Role::Button, is_enabled, label)
    }
}

pub fn pill_width(ui: &Ui, label: &str) -> f32 {
    pill_size(&pill_text(ui, label), 0.).x
}

fn pill_size(text: &egui::Galley, icon_width: f32) -> Vec2 {
    let width = PADDING * 2.0 + icon_width + text.size().x;
    Vec2::new(width.max(40.0), PILL_HEIGHT)
}

fn pill_text(ui: &Ui, label: &str) -> std::sync::Arc<egui::Galley> {
    ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(12.5),
        Color32::PLACEHOLDER,
    )
}

fn pill(
    ui: &mut Ui,
    id: Id,
    icon: Option<IconKind>,
    label: &str,
    active: bool,
    style: PillStyle,
    theme: &Theme,
) -> Response {
    let text = pill_text(ui, label);
    let icon_width = if icon.is_some() { ICON + ICON_GAP } else { 0.0 };
    let (rect, response) = ui.allocate_exact_size(pill_size(&text, icon_width), Sense::click());
    let is_enabled = ui.is_enabled();
    response.widget_info(|| button_info(is_enabled, active, label));
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let hover = ui
        .ctx()
        .animate_bool_with_time(id.with("h"), response.hovered(), 0.10);
    let colors = style.colors(active, hover, theme);

    let painter = ui.painter();
    let border = Stroke::new(1.0_f32, colors.border);
    painter.rect(rect, cr(7.0), colors.fill, border, StrokeKind::Inside);
    if response.has_focus() {
        let outline = Stroke::new(1.0_f32, colors.text);
        painter.rect_stroke(rect.shrink(2.0), cr(5.0), outline, StrokeKind::Inside);
    }
    let left = rect.center().x - (icon_width + text.size().x) * 0.5;
    if let Some(icon) = icon {
        let corner = Pos2::new(left, rect.center().y - ICON * 0.5);
        let place = Rect::from_min_size(corner, Vec2::splat(ICON));
        paint_icon(painter, place, icon, colors.icon, 1.45);
    }
    let corner = Pos2::new(left + icon_width, rect.center().y - text.size().y * 0.5);
    painter.galley(corner, text, colors.text);
    response
}

pub fn setting_toggle(ui: &mut Ui, title: &str, note: &str, on: &mut bool, theme: &Theme) -> bool {
    setting_row(ui, title, note, theme, |ui| {
        toggle_switch(ui, title, on, theme)
    })
}

fn toggle_switch(ui: &mut Ui, label: &str, on: &mut bool, theme: &Theme) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(34.0, 19.0), Sense::click());
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let changed = response.clicked();
    if changed {
        *on = !*on;
    }
    let is_enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Switch, is_enabled, *on, label));
    let slide = ui.ctx().animate_bool_with_time(response.id, *on, 0.12);
    let (track, border) = if *on {
        (theme.accent, theme.accent)
    } else {
        (theme.surface_hi, theme.stroke)
    };
    let border = Stroke::new(1.0_f32, border);
    let painter = ui.painter();
    painter.rect(rect, cr(10.0), track, border, StrokeKind::Inside);
    if response.has_focus() {
        let outline = Stroke::new(1.0_f32, theme.text);
        painter.rect_stroke(rect.expand(2.0), cr(12.0), outline, StrokeKind::Inside);
    }
    let x = egui::lerp((rect.left() + 9.5)..=(rect.right() - 9.5), slide);
    let knob = if theme.dark || *on {
        Color32::WHITE
    } else {
        theme.text
    };
    painter.circle_filled(Pos2::new(x, rect.center().y), 6.8, knob);
    changed
}

#[cfg(test)]
mod tests {
    use super::PillStyle;
    use crate::theme::{ThemeKind, contrast, theme_for};

    #[test]
    fn text_on_a_solid_button_is_readable() {
        for kind in ThemeKind::ALL {
            let theme = theme_for(kind);
            for style in [PillStyle::Primary, PillStyle::Danger] {
                for hover in [0.0, 1.0] {
                    let colors = style.colors(false, hover, &theme);
                    let contrast = contrast(colors.text, colors.fill);
                    assert!(contrast >= 4.5, "{}: {contrast:.2}", theme.name);
                }
            }
        }
    }
}

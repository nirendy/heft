use crate::theme::{Theme, lerp_color, lighten, with_alpha};
use crate::tr;
use egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Key, KeyboardShortcut, Mesh,
    Modifiers, Painter, Pos2, Rect, Response, Role, Sense, Shadow, Shape, Stroke, Ui, Vec2,
    WidgetInfo,
};
use heft_core::format::format_bytes;
use std::f32::consts::{PI, TAU};

pub fn cr(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}

pub fn card_shadow(painter: &Painter, rect: Rect, radius: f32, strength: f32, theme: &Theme) {
    let alpha = if theme.dark { 0.34 } else { 0.11 } * strength;
    let s = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: with_alpha(Color32::BLACK, alpha),
    };
    painter.add(s.as_shape(rect, cr(radius)));
}

pub fn vgradient(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(Shape::mesh(mesh));
}

pub fn glow(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    let mut mesh = Mesh::default();
    let n = 56;
    mesh.colored_vertex(center, color);
    for i in 0..=n {
        let a = i as f32 / n as f32 * TAU;
        mesh.colored_vertex(center + Vec2::angled(a) * radius, Color32::TRANSPARENT);
    }
    for i in 1..=n as u32 {
        mesh.add_triangle(0, i, i + 1);
    }
    painter.add(Shape::mesh(mesh));
}

pub fn rounded_hgradient(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    left: Color32,
    right: Color32,
) {
    if rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }
    let r = radius.min(rect.height() * 0.5).min(rect.width() * 0.5);
    let mut pts = Vec::with_capacity(36);
    let corners = [
        (Pos2::new(rect.right() - r, rect.top() + r), -PI / 2.0),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0),
        (Pos2::new(rect.left() + r, rect.bottom() - r), PI / 2.0),
        (Pos2::new(rect.left() + r, rect.top() + r), PI),
    ];
    for (c, start) in corners {
        for i in 0..=6 {
            let a = start + (PI / 2.0) * i as f32 / 6.0;
            pts.push(c + Vec2::angled(a) * r);
        }
    }
    let color_at = |x: f32| {
        lerp_color(
            left,
            right,
            ((x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0),
        )
    };
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), color_at(rect.center().x));
    for p in &pts {
        mesh.colored_vertex(*p, color_at(p.x));
    }
    let n = pts.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(Shape::mesh(mesh));
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PillStyle {
    Primary,
    Danger,
    Subtle,
    Ghost,
}

pub fn pill_button(
    ui: &mut Ui,
    id: Id,
    label: &str,
    active: bool,
    style: PillStyle,
    theme: &Theme,
) -> Response {
    let font = FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), theme.text);
    let desired = Vec2::new((galley.size().x + 20.0).max(40.0), 26.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, active, label));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let h = ui
        .ctx()
        .animate_bool_with_time(id.with("h"), resp.hovered(), 0.10);

    let (fill, border, fg) = if active {
        (
            lerp_color(
                with_alpha(theme.accent, 0.24),
                with_alpha(theme.accent, 0.34),
                h,
            ),
            theme.accent,
            theme.text,
        )
    } else {
        match style {
            PillStyle::Primary => (
                lerp_color(theme.accent, lighten(theme.accent, 0.08), h),
                Color32::TRANSPARENT,
                Color32::WHITE,
            ),
            PillStyle::Danger => (
                lerp_color(theme.danger, lighten(theme.danger, 0.08), h),
                Color32::TRANSPARENT,
                Color32::WHITE,
            ),
            PillStyle::Subtle => (
                lerp_color(theme.surface, theme.surface_hi, h),
                lerp_color(theme.stroke, theme.accent, h * 0.6),
                theme.text,
            ),
            PillStyle::Ghost => (
                lerp_color(Color32::TRANSPARENT, theme.surface_hi, h),
                Color32::TRANSPARENT,
                lerp_color(theme.text_dim, theme.text, h),
            ),
        }
    };
    let border = if resp.has_focus() { theme.text } else { border };

    let p = ui.painter();
    p.rect_filled(rect, cr(7.0), fill);
    if border != Color32::TRANSPARENT {
        p.rect_stroke(
            rect,
            cr(7.0),
            Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );
    }
    p.galley(
        rect.center() - galley.size() * 0.5,
        ui.painter().layout_no_wrap(label.to_string(), font, fg),
        fg,
    );
    resp
}

pub fn card<R>(ui: &mut Ui, theme: &Theme, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(theme.surface)
        .stroke(Stroke::new(1.0_f32, theme.stroke))
        .corner_radius(cr(10.0))
        .inner_margin(egui::Margin::same(12))
        .show(ui, add_contents)
        .inner
}

pub fn badge(ui: &mut Ui, text: &str, bg: Color32, fg: Color32) -> Response {
    let font = FontId::proportional(11.0);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, fg);
    let size = Vec2::new(galley.size().x + 12.0, 18.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, cr(9.0), bg);
    ui.painter()
        .galley(rect.center() - galley.size() * 0.5, galley, fg);
    response
}

pub fn with_shortcut(ui: &Ui, text: &str, key: Key) -> String {
    let shortcut = KeyboardShortcut::new(Modifiers::COMMAND, key);
    let shortcut = ui.ctx().format_shortcut(&shortcut);
    format!(tr!(with_shortcut_fmt), text = text, shortcut = shortcut)
}

pub fn setting_row(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    theme: &Theme,
    add_control: impl FnOnce(&mut Ui),
) {
    ui.horizontal(|ui| {
        let title = egui::RichText::new(title).size(12.5).color(theme.text);
        if subtitle.is_empty() {
            ui.set_min_height(26.0);
            ui.label(title);
        } else {
            ui.vertical(|ui| {
                ui.label(title);
                let note = egui::RichText::new(subtitle).size(11.0);
                ui.label(note.color(theme.text_dim));
            });
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            add_control(ui);
        });
    });
}

pub fn toggle_switch(ui: &mut Ui, on: &mut bool, theme: &Theme) -> bool {
    let desired = Vec2::new(34.0, 19.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let changed = resp.clicked();
    if changed {
        *on = !*on;
    }
    let anim = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
    let track_fill = if *on { theme.accent } else { theme.surface_hi };
    let border = if *on { theme.accent } else { theme.stroke };
    let p = ui.painter();
    p.rect_filled(rect, cr(10.0), track_fill);
    p.rect_stroke(
        rect,
        cr(10.0),
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    let knob_r = 6.8;
    let x = egui::lerp((rect.left() + 9.5)..=(rect.right() - 9.5), anim);
    p.circle_filled(
        Pos2::new(x, rect.center().y),
        knob_r,
        if theme.dark || *on {
            Color32::WHITE
        } else {
            theme.text
        },
    );
    changed
}

pub fn capacity_meter(
    ui: &mut Ui,
    used: u64,
    total: u64,
    reclaimable: u64,
    label: &str,
    theme: &Theme,
) {
    let free = total.saturating_sub(used);
    let used_frac = if total == 0 {
        0.0
    } else {
        (used as f64 / total as f64).clamp(0.0, 1.0) as f32
    };
    let rec_frac = if total == 0 {
        0.0
    } else {
        (reclaimable.min(used) as f64 / total as f64).clamp(0.0, 1.0) as f32
    };

    const WIDTH_FOR_ONE_LINE: f32 = 420.0;
    let title = egui::RichText::new(label).size(12.0).strong();
    let title = title.color(theme.text);
    let amounts = egui::RichText::new(format!(
        tr!(free_of_used_fmt),
        format_bytes(free),
        format_bytes(total),
        format_bytes(used),
        if reclaimable > 0 {
            format!(tr!(reclaimable_fmt), format_bytes(reclaimable))
        } else {
            String::new()
        }
    ));
    let amounts = amounts.size(11.5).color(theme.text_dim);
    if ui.available_width() < WIDTH_FOR_ONE_LINE {
        ui.label(title);
        ui.add(egui::Label::new(amounts).truncate());
    } else {
        ui.horizontal(|ui| {
            ui.label(title);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(amounts);
            });
        });
    }

    let avail_w = ui.available_width().max(60.0);
    let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 8.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(bar_rect, cr(4.0), theme.bg_bottom);

    let used_w = (bar_rect.width() * used_frac).max(if used > 0 { 3.0 } else { 0.0 });
    if used_w > 0.0 {
        let used_rect = Rect::from_min_size(bar_rect.min, Vec2::new(used_w, bar_rect.height()));
        rounded_hgradient(p, used_rect, 4.0, theme.accent, theme.accent2);
    }

    if rec_frac > 0.0 {
        let rec_w = (bar_rect.width() * rec_frac).min(used_w);
        let rec_rect = Rect::from_min_size(
            Pos2::new(bar_rect.left() + used_w - rec_w, bar_rect.top()),
            Vec2::new(rec_w, bar_rect.height()),
        );
        p.rect_filled(rec_rect, cr(3.0), theme.warn);
    }
}

pub fn truncate_text(painter: &Painter, text: &str, font: &FontId, max_w: f32) -> String {
    if max_w <= 6.0 {
        return String::new();
    }
    if painter
        .layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE)
        .size()
        .x
        <= max_w
    {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let mut candidate: String = chars[..mid].iter().collect();
        candidate.push('…');
        let w = painter
            .layout_no_wrap(candidate, font.clone(), Color32::WHITE)
            .size()
            .x;
        if w <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        String::new()
    } else {
        let mut out: String = chars[..lo].iter().collect();
        out.push('…');
        out
    }
}

pub fn paint_tooltip_card(
    painter: &Painter,
    pos: Pos2,
    bounds: Rect,
    title: &str,
    subtitle: &str,
    detail: Option<&str>,
    theme: &Theme,
) {
    let f_title = FontId::proportional(12.5);
    let f_sub = FontId::proportional(11.5);
    let g_title = painter.layout_no_wrap(title.to_string(), f_title, theme.text);
    let g_sub = painter.layout_no_wrap(subtitle.to_string(), f_sub.clone(), theme.accent);
    let g_det = detail.map(|d| painter.layout_no_wrap(d.to_string(), f_sub, theme.text_dim));

    let w = g_title
        .size()
        .x
        .max(g_sub.size().x)
        .max(g_det.as_ref().map_or(0.0, |g| g.size().x))
        + 20.0;
    let h = 16.0
        + g_title.size().y
        + g_sub.size().y
        + g_det.as_ref().map_or(0.0, |g| g.size().y + 3.0)
        + 4.0;

    let mut x = pos.x + 14.0;
    let mut y = pos.y + 14.0;
    if x + w > bounds.right() - 8.0 {
        x = (pos.x - w - 12.0).max(bounds.left() + 8.0);
    }
    if y + h > bounds.bottom() - 8.0 {
        y = (pos.y - h - 12.0).max(bounds.top() + 8.0);
    }
    let card_rect = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h));
    card_shadow(painter, card_rect, 8.0, 1.0, theme);
    painter.rect_filled(card_rect, cr(8.0), theme.surface);
    painter.rect_stroke(
        card_rect,
        cr(8.0),
        Stroke::new(1.0_f32, theme.stroke),
        egui::StrokeKind::Inside,
    );

    let mut cy = card_rect.top() + 8.0;
    painter.galley(Pos2::new(card_rect.left() + 10.0, cy), g_title, theme.text);
    cy += 17.0;
    painter.galley(Pos2::new(card_rect.left() + 10.0, cy), g_sub, theme.accent);
    if let Some(gd) = g_det {
        cy += 16.0;
        painter.galley(Pos2::new(card_rect.left() + 10.0, cy), gd, theme.text_dim);
    }
}

pub fn text_center(painter: &Painter, pos: Pos2, text: &str, font: FontId, color: Color32) {
    painter.text(pos, Align2::CENTER_CENTER, text, font, color);
}

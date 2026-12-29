use crate::{paint_filled_line, tr};
pub struct Sparkline<'a> {
    pub values: &'a [f32],
    pub max_val: f32,
    pub line_color: Color32,
    pub title: &'a str,
    pub current_label: &'a str,
    pub height: f32,
}
use crate::theme::{Theme, lerp_color, with_alpha};
use crate::widgets::cr;
use egui::{self, Color32, FontId, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

const NARROWEST_CORE: f32 = 56.0;
const MOST_CORE_COLUMNS: usize = 8;

pub fn paint_sparkline_area(ui: &mut Ui, input: Sparkline<'_>, theme: &Theme) -> Response {
    let Sparkline {
        values,
        max_val,
        line_color,
        title,
        current_label,
        height,
    } = input;
    let avail_w = ui.available_width().max(120.0);

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(title)
                .size(12.5)
                .strong()
                .color(theme.text),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(current_label)
                    .size(12.5)
                    .strong()
                    .color(line_color),
            );
        });
    });

    let (rect, chart) = ui.allocate_exact_size(Vec2::new(avail_w, height), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, cr(8.0), theme.bg_bottom);
    p.rect_stroke(
        rect,
        cr(8.0),
        Stroke::new(1.0_f32, theme.stroke),
        egui::StrokeKind::Inside,
    );

    for frac in [0.25, 0.5, 0.75] {
        let y = rect.bottom() - rect.height() * frac;
        p.line_segment(
            [
                Pos2::new(rect.left() + 1.0, y),
                Pos2::new(rect.right() - 1.0, y),
            ],
            Stroke::new(0.8_f32, with_alpha(theme.stroke, 0.55)),
        );
    }

    if values.len() >= 2 {
        let denom = (values.len() - 1) as f32;
        let max_v = max_val.max(1.0);
        let pad_rect = rect.shrink2(Vec2::new(2.0, 4.0));
        let mut pts = Vec::with_capacity(values.len());
        for (i, &val) in values.iter().enumerate() {
            let x = pad_rect.left() + (i as f32 / denom) * pad_rect.width();
            let norm = (val / max_v).clamp(0.0, 1.0);
            let y = pad_rect.bottom() - norm * pad_rect.height();
            pts.push(Pos2::new(x, y));
        }

        let stroke = Stroke::new(1.8_f32, line_color);
        paint_filled_line(&p, pts, pad_rect.bottom(), stroke, [0.32, 0.02]);
    } else {
        p.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            tr!(collecting_samples),
            FontId::proportional(11.5),
            theme.text_dim,
        );
    }
    chart
}

pub fn load_color(share: f32, theme: &Theme) -> Color32 {
    let share = share.clamp(0.0, 1.0);
    if share < 0.55 {
        lerp_color(theme.ok, theme.warn, share / 0.55)
    } else {
        lerp_color(theme.warn, theme.danger, (share - 0.55) / 0.45)
    }
}

fn core_columns(cores: usize, fit: usize) -> usize {
    let most = fit.clamp(1, MOST_CORE_COLUMNS);
    let rows = cores.div_ceil(most);
    cores.div_ceil(rows)
}

pub fn paint_core_grid(
    ui: &mut Ui,
    per_core_pct: &[f32],
    efficiency_cores: Option<usize>,
    theme: &Theme,
) {
    if per_core_pct.is_empty() {
        return;
    }
    let spacing = 6.0;
    let fit = (ui.available_width() + spacing) / (NARROWEST_CORE + spacing);
    let cols = core_columns(per_core_pct.len(), fit as usize);
    let width = (ui.available_width() + spacing) / cols as f32 - spacing;
    egui::Grid::new("heft_core_grid")
        .num_columns(cols)
        .spacing(Vec2::new(spacing, 5.0))
        .show(ui, |ui| {
            for (idx, &pct) in per_core_pct.iter().enumerate() {
                let norm = (pct / 100.0).clamp(0.0, 1.0);
                let col = load_color(norm, theme);
                let (kind, number, hint) = match efficiency_cores {
                    Some(count) if idx < count => ("E", idx + 1, tr!(core_efficiency)),
                    Some(count) => ("P", idx - count + 1, tr!(core_performance)),
                    None => ("C", idx + 1, tr!(core_any)),
                };
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(width, 18.0), Sense::hover());
                response.on_hover_text(format!(tr!(core_hint_fmt), hint, number));
                let p = ui.painter();
                p.rect_filled(rect, cr(4.0), theme.bg_bottom);
                let fill_w = (rect.width() * norm).max(if pct > 0.5 { 2.0 } else { 0.0 });
                if fill_w > 0.0 {
                    p.rect_filled(
                        Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height())),
                        cr(4.0),
                        with_alpha(col, 0.78),
                    );
                }
                p.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!(tr!(core_load_fmt), kind = kind, number = number, pct = pct),
                    FontId::proportional(10.5),
                    theme.text,
                );
                if (idx + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
}

use crate::theme::{Theme, with_alpha};
use crate::tr;
use egui::{Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2};

pub struct HistorySeries<'a> {
    pub values: &'a [f32],
    pub max_val: f32,
    pub color: Color32,
}

pub fn paint_history(painter: &Painter, rect: Rect, series: &HistorySeries<'_>, theme: &Theme) {
    if waits_for_samples(painter, rect, &[series], theme) {
        return;
    }
    paint_area(painter, rect.bottom(), rect.top(), rect, series);
}

pub fn paint_mirrored_history(
    painter: &Painter,
    rect: Rect,
    above: &HistorySeries<'_>,
    below: &HistorySeries<'_>,
    theme: &Theme,
) {
    if waits_for_samples(painter, rect, &[above, below], theme) {
        return;
    }
    let middle = rect.center().y;
    paint_area(painter, middle, rect.top(), rect, above);
    paint_area(painter, middle, rect.bottom(), rect, below);
}

fn waits_for_samples(
    painter: &Painter,
    rect: Rect,
    series: &[&HistorySeries<'_>],
    theme: &Theme,
) -> bool {
    let waits = series.iter().any(|series| series.values.len() < 2);
    if waits {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            tr!(collecting_samples),
            FontId::proportional(11.5),
            theme.text_dim,
        );
    }
    waits
}

fn paint_area(painter: &Painter, base: f32, peak: f32, rect: Rect, series: &HistorySeries<'_>) {
    let step = rect.width() / (series.values.len() - 1) as f32;
    let highest = series.max_val.max(f32::EPSILON);
    let mut mesh = Mesh::default();
    let mut line = Vec::with_capacity(series.values.len());
    for (index, value) in series.values.iter().enumerate() {
        let x = rect.left() + step * index as f32;
        let y = egui::lerp(base..=peak, (value / highest).clamp(0.0, 1.0));
        line.push(Pos2::new(x, y));
        mesh.colored_vertex(Pos2::new(x, y), with_alpha(series.color, 0.85));
        mesh.colored_vertex(Pos2::new(x, base), with_alpha(series.color, 0.45));
    }
    for index in 0..(line.len() - 1) as u32 {
        let first = index * 2;
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 3, first + 2);
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(line, Stroke::new(1.0_f32, series.color)));
}

pub fn paint_columns(painter: &Painter, rect: Rect, columns: &[(f32, Color32)], theme: &Theme) {
    let step = rect.width() / columns.len().max(1) as f32;
    let gap = (step * 0.25).min(3.0);
    let radius = crate::cr((step * 0.2).min(2.0));
    for (index, (share, color)) in columns.iter().enumerate() {
        let corner = Pos2::new(rect.left() + step * index as f32 + gap / 2.0, rect.top());
        let column = Rect::from_min_size(corner, Vec2::new(step - gap, rect.height()));
        painter.rect_filled(column, radius, theme.bg_bottom);
        let filled = (share.clamp(0.0, 1.0) * column.height()).max(1.0);
        let level = column.with_min_y(column.bottom() - filled);
        painter.rect_filled(level, radius, *color);
    }
}

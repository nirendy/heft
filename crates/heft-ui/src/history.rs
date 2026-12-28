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
    let point = |(index, value): (usize, &f32)| {
        let x = rect.left() + step * index as f32;
        let y = egui::lerp(base..=peak, (value / highest).clamp(0.0, 1.0));
        Pos2::new(x, y)
    };
    let line = series.values.iter().enumerate().map(point).collect();
    let stroke = Stroke::new(1.0_f32, series.color);
    paint_filled_line(painter, line, base, stroke, [0.85, 0.45]);
}

pub fn paint_filled_line(
    painter: &Painter,
    line: Vec<Pos2>,
    base: f32,
    stroke: Stroke,
    [at_line, at_base]: [f32; 2],
) {
    let mut mesh = Mesh::default();
    for point in &line {
        mesh.colored_vertex(*point, with_alpha(stroke.color, at_line));
        mesh.colored_vertex(Pos2::new(point.x, base), with_alpha(stroke.color, at_base));
    }
    for index in 0..line.len().saturating_sub(1) as u32 {
        let first = index * 2;
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 3, first + 2);
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(line, stroke));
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

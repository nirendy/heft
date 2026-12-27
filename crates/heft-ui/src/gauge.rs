use crate::theme::Theme;
use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, Vec2};
use std::f32::consts::{FRAC_PI_2, TAU};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub share: f32,
    pub color: Color32,
}

fn spans(segments: &[Segment]) -> Vec<(f32, f32, Color32)> {
    let mut start = 0.0_f32;
    let mut spans = Vec::with_capacity(segments.len());
    for segment in segments {
        let end = (start + segment.share.max(0.0)).min(1.0);
        if end > start {
            spans.push((start, end, segment.color));
        }
        start = end;
    }
    spans
}

pub fn paint_segmented_ring(
    painter: &Painter,
    rect: Rect,
    thickness: f32,
    segments: &[Segment],
    theme: &Theme,
) {
    let center = rect.center();
    let radius = (rect.width().min(rect.height()) - thickness) / 2.0;
    let at = |share: f32| center + Vec2::angled(share * TAU - FRAC_PI_2) * radius;
    let track = (0..96).map(|step| at(step as f32 / 96.0)).collect();
    painter.add(Shape::closed_line(
        track,
        Stroke::new(thickness, theme.neutral),
    ));
    for (start, end, color) in spans(segments).into_iter().rev() {
        let steps = ((end - start) * 96.0).ceil().max(1.0);
        let points: Vec<Pos2> = (0..=steps as usize)
            .map(|step| at(egui::lerp(start..=end, step as f32 / steps)))
            .collect();
        painter.add(Shape::line(points, Stroke::new(thickness, color)));
        for cap in [start, end] {
            painter.circle_filled(at(cap), thickness / 2.0, color);
        }
    }
}

pub fn paint_segmented_bar(painter: &Painter, rect: Rect, segments: &[Segment], theme: &Theme) {
    let radius = (rect.height() / 2.0).min(4.0) as u8;
    painter.rect_filled(rect, CornerRadius::same(radius), theme.neutral);
    for (start, end, color) in spans(segments) {
        let left = if start <= 0.0 { radius } else { 0 };
        let right = if end >= 1.0 { radius } else { 0 };
        let corners = CornerRadius {
            nw: left,
            sw: left,
            ne: right,
            se: right,
        };
        let x = |share: f32| rect.left() + rect.width() * share;
        let part = rect.with_min_x(x(start)).with_max_x(x(end));
        painter.rect_filled(part, corners, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_follow_each_other_and_never_pass_the_whole() {
        let segment = |share| Segment {
            share,
            color: Color32::WHITE,
        };
        let shares = [0.25, 0.0, -1.0, 0.5, 0.5, 0.5].map(segment);
        let found: Vec<_> = spans(&shares).iter().map(|s| (s.0, s.1)).collect();
        assert_eq!(found, [(0.0, 0.25), (0.25, 0.75), (0.75, 1.0)]);
    }
}

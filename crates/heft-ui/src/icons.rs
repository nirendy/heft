pub struct ArrowHead {
    pub head_len: f32,
    pub at_end: bool,
}
pub struct NavItem<'a> {
    pub kind: IconKind,
    pub label: &'a str,
    pub trailing: Option<(&'a str, Color32)>,
    pub active: bool,
    pub indent: f32,
}
use crate::theme::{Theme, with_alpha};
use crate::widgets::{PillStyle, cr};
use egui::{
    self, Color32, CornerRadius, CursorIcon, FontId, Id, Painter, Pos2, Rect, Response, Role,
    Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo,
};
use std::f32::consts::TAU;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconKind {
    Settings,
    Diff,
    Snapshot,
    Activity,
    Network,
    Refresh,
    Disk,
    Cpu,
    Memory,
    Lenses,
    Cleanup,
    HostLocal,
    HostRemote,
    Plus,
    Split,
    Inspector,
    Search,
    Trash,
    Close,
    Swap,
    Pin,
    Edit,
    Folder,
    Shield,
    Palette,
    Sliders,
    Bell,
    ChevronRight,
    ChevronDown,
    Clock,
    Thermometer,
    Pulse,
    ArrowUp,
    ArrowDown,
    MenuBar,
    OpenWindow,
}

pub fn paint_icon(painter: &Painter, rect: Rect, kind: IconKind, color: Color32, stroke_w: f32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.42;
    let stroke = Stroke::new(stroke_w, color);

    match kind {
        IconKind::Settings => {
            painter.circle_stroke(c, r * 0.34, stroke);
            let inner = r * 0.66;
            let outer = r * 0.96;
            let teeth = 8;
            let mut pts = Vec::with_capacity(teeth * 2 + 1);
            for i in 0..teeth {
                let a0 = i as f32 * TAU / teeth as f32 - 0.14;
                let a1 = i as f32 * TAU / teeth as f32 + 0.14;
                let a_mid = (i as f32 + 0.5) * TAU / teeth as f32;
                pts.push(c + Vec2::angled(a0) * outer);
                pts.push(c + Vec2::angled(a1) * outer);
                pts.push(c + Vec2::angled(a_mid - 0.16) * inner);
                pts.push(c + Vec2::angled(a_mid + 0.16) * inner);
            }
            if let Some(first) = pts.first().copied() {
                pts.push(first);
            }
            painter.add(Shape::line(pts, stroke));
        }
        IconKind::Diff => {
            let top_left = Pos2::new(c.x - r * 0.46, c.y - r * 0.52);
            let bot_right = Pos2::new(c.x + r * 0.46, c.y + r * 0.52);
            let node_r = r * 0.20;
            painter.circle_stroke(top_left, node_r, stroke);
            painter.circle_stroke(bot_right, node_r, stroke);
            painter.line_segment(
                [
                    Pos2::new(top_left.x, top_left.y + node_r),
                    Pos2::new(top_left.x, c.y + r * 0.72),
                ],
                stroke,
            );
            painter.add(Shape::line(
                vec![
                    Pos2::new(top_left.x + node_r, top_left.y),
                    Pos2::new(c.x + r * 0.20, top_left.y),
                    Pos2::new(bot_right.x, c.y),
                    Pos2::new(bot_right.x, bot_right.y - node_r),
                ],
                stroke,
            ));
            let ax = top_left.x + node_r * 1.4;
            let ay = top_left.y;
            painter.line_segment(
                [Pos2::new(ax, ay), Pos2::new(ax + r * 0.2, ay - r * 0.18)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(ax, ay), Pos2::new(ax + r * 0.2, ay + r * 0.18)],
                stroke,
            );
        }
        IconKind::Snapshot => {
            painter.circle_stroke(c, r * 0.84, stroke);
            painter.circle_filled(c, (r * 0.22).max(1.8), color);
        }
        IconKind::Activity => {
            let x0 = c.x - r * 0.52;
            let x1 = c.x;
            let x2 = c.x + r * 0.52;
            let base_y = c.y + r * 0.64;
            let bar_stroke = Stroke::new((stroke_w * 1.15).max(1.6), color);
            painter.line_segment(
                [Pos2::new(x0, base_y), Pos2::new(x0, c.y + r * 0.05)],
                bar_stroke,
            );
            painter.line_segment(
                [Pos2::new(x1, base_y), Pos2::new(x1, c.y - r * 0.62)],
                bar_stroke,
            );
            painter.line_segment(
                [Pos2::new(x2, base_y), Pos2::new(x2, c.y - r * 0.28)],
                bar_stroke,
            );
        }
        IconKind::Network => {
            let stroke = Stroke::new((stroke_w * 1.1).max(1.5), color);
            for (side, up) in [(-0.38, 1.0), (0.38, -1.0)] {
                let x = c.x + r * side;
                let tip = Pos2::new(x, c.y - r * 0.68 * up);
                let end = Pos2::new(x, c.y + r * 0.68 * up);
                painter.line_segment([end, tip], stroke);
                for wing in [-0.32, 0.32] {
                    let back = Pos2::new(x + r * wing, tip.y + r * 0.36 * up);
                    painter.line_segment([tip, back], stroke);
                }
            }
        }
        IconKind::Refresh => {
            paint_arc_arrow(
                painter,
                c,
                r * 0.78,
                -2.55,
                -0.35,
                stroke,
                ArrowHead {
                    head_len: r * 0.26,
                    at_end: true,
                },
            );
            paint_arc_arrow(
                painter,
                c,
                r * 0.78,
                0.58,
                2.78,
                stroke,
                ArrowHead {
                    head_len: r * 0.26,
                    at_end: true,
                },
            );
        }
        IconKind::Disk => {
            let box_rect = Rect::from_center_size(c, Vec2::new(r * 1.68, r * 1.38));
            painter.rect_stroke(box_rect, cr(3.0), stroke, StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(box_rect.left() + r * 0.15, c.y + r * 0.18),
                    Pos2::new(box_rect.right() - r * 0.15, c.y + r * 0.18),
                ],
                stroke,
            );
            painter.circle_filled(
                Pos2::new(box_rect.right() - r * 0.34, box_rect.bottom() - r * 0.24),
                1.4,
                color,
            );
        }
        IconKind::Cpu => {
            let body = Rect::from_center_size(c, Vec2::splat(r * 1.18));
            painter.rect_stroke(body, cr(2.5), stroke, StrokeKind::Inside);
            let core = Rect::from_center_size(c, Vec2::splat(r * 0.52));
            painter.rect_stroke(core, cr(1.5), stroke, StrokeKind::Inside);
            for off in [-r * 0.28, r * 0.28] {
                painter.line_segment(
                    [
                        Pos2::new(c.x + off, body.top()),
                        Pos2::new(c.x + off, body.top() - r * 0.28),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        Pos2::new(c.x + off, body.bottom()),
                        Pos2::new(c.x + off, body.bottom() + r * 0.28),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        Pos2::new(body.left(), c.y + off),
                        Pos2::new(body.left() - r * 0.28, c.y + off),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        Pos2::new(body.right(), c.y + off),
                        Pos2::new(body.right() + r * 0.28, c.y + off),
                    ],
                    stroke,
                );
            }
        }
        IconKind::Memory => {
            let card_rect = Rect::from_center_size(c, Vec2::new(r * 1.72, r * 1.08));
            painter.rect_stroke(card_rect, cr(2.5), stroke, StrokeKind::Inside);
            for dx in [-r * 0.42, 0.0, r * 0.42] {
                let chip =
                    Rect::from_center_size(Pos2::new(c.x + dx, c.y), Vec2::new(r * 0.24, r * 0.52));
                painter.rect_stroke(chip, cr(1.0), stroke, StrokeKind::Inside);
            }
            for dx in [-r * 0.5, -r * 0.16, r * 0.16, r * 0.5] {
                painter.line_segment(
                    [
                        Pos2::new(c.x + dx, card_rect.bottom()),
                        Pos2::new(c.x + dx, card_rect.bottom() + r * 0.26),
                    ],
                    stroke,
                );
            }
        }
        IconKind::Lenses => {
            let top = c.y - r * 0.72;
            let mid = c.y - r * 0.14;
            let bot = c.y + r * 0.44;
            let dx = r * 0.85;
            let dy = r * 0.34;
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x, top),
                    Pos2::new(c.x + dx, top + dy),
                    Pos2::new(c.x, top + dy * 2.0),
                    Pos2::new(c.x - dx, top + dy),
                    Pos2::new(c.x, top),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x - dx, mid + dy * 0.4),
                    Pos2::new(c.x, mid + dy * 1.4),
                    Pos2::new(c.x + dx, mid + dy * 0.4),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x - dx, bot),
                    Pos2::new(c.x, bot + dy),
                    Pos2::new(c.x + dx, bot),
                ],
                stroke,
            ));
        }
        IconKind::Cleanup => {
            painter.line_segment(
                [
                    Pos2::new(c.x + r * 0.58, c.y - r * 0.68),
                    Pos2::new(c.x - r * 0.15, c.y + r * 0.12),
                ],
                stroke,
            );
            let head = [
                Pos2::new(c.x - r * 0.48, c.y - r * 0.02),
                Pos2::new(c.x + r * 0.05, c.y + r * 0.46),
                Pos2::new(c.x - r * 0.56, c.y + r * 0.74),
                Pos2::new(c.x - r * 0.80, c.y + r * 0.42),
                Pos2::new(c.x - r * 0.48, c.y - r * 0.02),
            ];
            painter.add(Shape::line(head.to_vec(), stroke));
        }
        IconKind::HostLocal => {
            let scr = Rect::from_center_size(
                Pos2::new(c.x, c.y - r * 0.12),
                Vec2::new(r * 1.45, r * 0.96),
            );
            painter.rect_stroke(scr, cr(2.0), stroke, StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.92, scr.bottom() + r * 0.24),
                    Pos2::new(c.x + r * 0.92, scr.bottom() + r * 0.24),
                ],
                stroke,
            );
        }
        IconKind::HostRemote => {
            painter.circle_stroke(c, r * 0.82, stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.82, c.y),
                    Pos2::new(c.x + r * 0.82, c.y),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - r * 0.82),
                    Pos2::new(c.x, c.y + r * 0.82),
                ],
                stroke,
            );
            let rx = r * 0.42;
            let ry = r * 0.80;
            let mut pts = Vec::with_capacity(17);
            for i in 0..=16 {
                let a = i as f32 / 16.0 * TAU;
                pts.push(Pos2::new(c.x + a.cos() * rx, c.y + a.sin() * ry));
            }
            painter.add(Shape::line(pts, stroke));
        }
        IconKind::Plus => {
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.68, c.y),
                    Pos2::new(c.x + r * 0.68, c.y),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - r * 0.68),
                    Pos2::new(c.x, c.y + r * 0.68),
                ],
                stroke,
            );
        }
        IconKind::Split => {
            let box_rect = Rect::from_center_size(c, Vec2::new(r * 1.65, r * 1.32));
            painter.rect_stroke(box_rect, cr(2.5), stroke, StrokeKind::Inside);
            painter.line_segment(
                [
                    Pos2::new(c.x, box_rect.top()),
                    Pos2::new(c.x, box_rect.bottom()),
                ],
                stroke,
            );
        }
        IconKind::Inspector => {
            let box_rect = Rect::from_center_size(c, Vec2::new(r * 1.65, r * 1.32));
            painter.rect_stroke(box_rect, cr(2.5), stroke, StrokeKind::Inside);
            let split_x = box_rect.right() - box_rect.width() * 0.36;
            painter.line_segment(
                [
                    Pos2::new(split_x, box_rect.top()),
                    Pos2::new(split_x, box_rect.bottom()),
                ],
                stroke,
            );
        }
        IconKind::Search => {
            let center = Pos2::new(c.x - r * 0.16, c.y - r * 0.16);
            let cr_rad = r * 0.54;
            painter.circle_stroke(center, cr_rad, stroke);
            painter.line_segment(
                [
                    center + Vec2::angled(std::f32::consts::FRAC_PI_4) * cr_rad,
                    Pos2::new(c.x + r * 0.72, c.y + r * 0.72),
                ],
                stroke,
            );
        }
        IconKind::Trash => {
            let top_y = c.y - r * 0.50;
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.72, top_y),
                    Pos2::new(c.x + r * 0.72, top_y),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.25, top_y),
                    Pos2::new(c.x - r * 0.20, top_y - r * 0.24),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.20, top_y - r * 0.24),
                    Pos2::new(c.x + r * 0.20, top_y - r * 0.24),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + r * 0.20, top_y - r * 0.24),
                    Pos2::new(c.x + r * 0.25, top_y),
                ],
                stroke,
            );
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x - r * 0.54, top_y),
                    Pos2::new(c.x - r * 0.44, c.y + r * 0.74),
                    Pos2::new(c.x + r * 0.44, c.y + r * 0.74),
                    Pos2::new(c.x + r * 0.54, top_y),
                ],
                stroke,
            ));
        }
        IconKind::Close => {
            let d = r * 0.56;
            painter.line_segment(
                [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + d, c.y - d), Pos2::new(c.x - d, c.y + d)],
                stroke,
            );
        }
        IconKind::Swap => {
            let y1 = c.y - r * 0.30;
            let y2 = c.y + r * 0.30;
            painter.line_segment(
                [Pos2::new(c.x - r * 0.72, y1), Pos2::new(c.x + r * 0.72, y1)],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + r * 0.42, y1 - r * 0.24),
                    Pos2::new(c.x + r * 0.72, y1),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x + r * 0.42, y1 + r * 0.24),
                    Pos2::new(c.x + r * 0.72, y1),
                ],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x - r * 0.72, y2), Pos2::new(c.x + r * 0.72, y2)],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.42, y2 - r * 0.24),
                    Pos2::new(c.x - r * 0.72, y2),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.42, y2 + r * 0.24),
                    Pos2::new(c.x - r * 0.72, y2),
                ],
                stroke,
            );
        }
        IconKind::MenuBar => {
            let screen = Rect::from_center_size(c, Vec2::new(r * 2.0, r * 1.6));
            painter.rect_stroke(screen, cr(2.0), stroke, StrokeKind::Middle);
            let bar = screen.with_max_y(screen.top() + r * 0.5);
            painter.rect_filled(bar, cr(1.0), color);
        }
        IconKind::OpenWindow => {
            let tip = Pos2::new(c.x + r * 0.85, c.y - r * 0.85);
            painter.line_segment([Pos2::new(c.x - r * 0.05, c.y + r * 0.05), tip], stroke);
            let head = [
                Vec2::new(-r * 0.75, 0.0),
                Vec2::ZERO,
                Vec2::new(0.0, r * 0.75),
            ];
            painter.add(Shape::line(head.map(|at| tip + at).to_vec(), stroke));
            let frame = [
                (-0.1, -0.7),
                (-0.8, -0.7),
                (-0.8, 0.8),
                (0.7, 0.8),
                (0.7, 0.1),
            ];
            let frame = frame.map(|(x, y)| Pos2::new(c.x + r * x, c.y + r * y));
            painter.add(Shape::line(frame.to_vec(), stroke));
        }
        IconKind::Pin => {
            painter.circle_stroke(Pos2::new(c.x, c.y - r * 0.36), r * 0.32, stroke);
            painter.line_segment(
                [
                    Pos2::new(c.x, c.y - r * 0.04),
                    Pos2::new(c.x, c.y + r * 0.78),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    Pos2::new(c.x - r * 0.42, c.y + r * 0.16),
                    Pos2::new(c.x + r * 0.42, c.y + r * 0.16),
                ],
                stroke,
            );
        }
        IconKind::Edit => {
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x - r * 0.65, c.y + r * 0.65),
                    Pos2::new(c.x - r * 0.52, c.y + r * 0.18),
                    Pos2::new(c.x + r * 0.38, c.y - r * 0.70),
                    Pos2::new(c.x + r * 0.70, c.y - r * 0.38),
                    Pos2::new(c.x - r * 0.18, c.y + r * 0.52),
                    Pos2::new(c.x - r * 0.65, c.y + r * 0.65),
                ],
                stroke,
            ));
        }
        IconKind::Folder => {
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x - r * 0.82, c.y - r * 0.58),
                    Pos2::new(c.x - r * 0.18, c.y - r * 0.58),
                    Pos2::new(c.x + r * 0.04, c.y - r * 0.34),
                    Pos2::new(c.x + r * 0.82, c.y - r * 0.34),
                    Pos2::new(c.x + r * 0.82, c.y + r * 0.60),
                    Pos2::new(c.x - r * 0.82, c.y + r * 0.60),
                    Pos2::new(c.x - r * 0.82, c.y - r * 0.58),
                ],
                stroke,
            ));
        }
        IconKind::Shield => {
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x, c.y - r * 0.80),
                    Pos2::new(c.x + r * 0.72, c.y - r * 0.48),
                    Pos2::new(c.x + r * 0.60, c.y + r * 0.25),
                    Pos2::new(c.x, c.y + r * 0.82),
                    Pos2::new(c.x - r * 0.60, c.y + r * 0.25),
                    Pos2::new(c.x - r * 0.72, c.y - r * 0.48),
                    Pos2::new(c.x, c.y - r * 0.80),
                ],
                stroke,
            ));
        }
        IconKind::Palette => {
            painter.circle_stroke(c, r * 0.78, stroke);
            for (dx, dy) in [
                (-r * 0.28, -r * 0.26),
                (r * 0.22, -r * 0.28),
                (-r * 0.26, r * 0.24),
            ] {
                painter.circle_filled(Pos2::new(c.x + dx, c.y + dy), 1.6, color);
            }
        }
        IconKind::Sliders => {
            for (y, kx) in [
                (c.y - r * 0.44, c.x - r * 0.22),
                (c.y, c.x + r * 0.26),
                (c.y + r * 0.44, c.x - r * 0.08),
            ] {
                painter.line_segment(
                    [Pos2::new(c.x - r * 0.76, y), Pos2::new(c.x + r * 0.76, y)],
                    stroke,
                );
                painter.circle_filled(Pos2::new(kx, y), 2.2, color);
            }
        }
        IconKind::Bell => {
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x - r * 0.62, c.y + r * 0.36),
                    Pos2::new(c.x - r * 0.44, c.y - r * 0.32),
                    Pos2::new(c.x, c.y - r * 0.68),
                    Pos2::new(c.x + r * 0.44, c.y - r * 0.32),
                    Pos2::new(c.x + r * 0.62, c.y + r * 0.36),
                    Pos2::new(c.x - r * 0.62, c.y + r * 0.36),
                ],
                stroke,
            ));
            painter.circle_filled(Pos2::new(c.x, c.y + r * 0.62), 1.8, color);
        }
        IconKind::ChevronRight => {
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x - r * 0.25, c.y - r * 0.50),
                    Pos2::new(c.x + r * 0.30, c.y),
                    Pos2::new(c.x - r * 0.25, c.y + r * 0.50),
                ],
                stroke,
            ));
        }
        IconKind::Clock => {
            painter.circle_stroke(c, r * 0.88, stroke);
            painter.add(Shape::line(
                vec![
                    c - Vec2::new(0.0, r * 0.52),
                    c,
                    c + Vec2::new(r * 0.40, 0.0),
                ],
                stroke,
            ));
        }
        IconKind::Thermometer => {
            let bulb = c + Vec2::new(0.0, r * 0.55);
            painter.circle_stroke(bulb, r * 0.36, stroke);
            painter.circle_filled(bulb, r * 0.16, color);
            let stem = Rect::from_min_max(
                c + Vec2::new(-r * 0.2, -r * 0.95),
                c + Vec2::new(r * 0.2, r * 0.25),
            );
            painter.rect_stroke(stem, cr(r * 0.2), stroke, StrokeKind::Middle);
        }
        IconKind::Pulse => {
            let beat = [
                (-1.0, 0.0),
                (-0.5, 0.0),
                (-0.2, -0.85),
                (0.2, 0.85),
                (0.5, 0.0),
                (1.0, 0.0),
            ];
            let points = beat.map(|(x, y)| c + Vec2::new(x, y) * r).to_vec();
            painter.add(Shape::line(points, stroke));
        }
        IconKind::ArrowUp | IconKind::ArrowDown => {
            let toward = if kind == IconKind::ArrowUp { -r } else { r };
            let tip = c + Vec2::new(0.0, toward * 0.85);
            painter.line_segment([c - Vec2::new(0.0, toward * 0.85), tip], stroke);
            let wing = |x: f32| tip + Vec2::new(x, -toward * 0.5);
            let head = vec![wing(-r * 0.5), tip, wing(r * 0.5)];
            painter.add(Shape::line(head, stroke));
        }
        IconKind::ChevronDown => {
            painter.add(Shape::line(
                vec![
                    Pos2::new(c.x - r * 0.50, c.y - r * 0.25),
                    Pos2::new(c.x, c.y + r * 0.30),
                    Pos2::new(c.x + r * 0.50, c.y - r * 0.25),
                ],
                stroke,
            ));
        }
    }
}

fn paint_arc_arrow(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    a0: f32,
    a1: f32,
    stroke: Stroke,
    input: ArrowHead,
) {
    let ArrowHead { head_len, at_end } = input;
    let steps = 14usize;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = a0 + (a1 - a0) * (i as f32 / steps as f32);
        pts.push(center + Vec2::angled(a) * radius);
    }
    if let Some(&tip) = if at_end { pts.last() } else { pts.first() } {
        let a = if at_end { a1 } else { a0 };
        let tangent = Vec2::new(-a.sin(), a.cos());
        let radial = Vec2::angled(a);
        let dir = if at_end { -tangent } else { tangent };
        painter.line_segment(
            [tip, tip + (dir + radial * 0.55).normalized() * head_len],
            stroke,
        );
        painter.line_segment(
            [tip, tip + (dir - radial * 0.55).normalized() * head_len],
            stroke,
        );
    }
    painter.add(Shape::line(pts, stroke));
}

pub fn icon_button(
    ui: &mut Ui,
    id: Id,
    kind: IconKind,
    size: f32,
    active: bool,
    tooltip: &str,
    theme: &Theme,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let h = ui
        .ctx()
        .animate_bool_with_time(id, resp.hovered() || active, 0.12);
    let bg = if active {
        with_alpha(theme.accent, 0.18)
    } else if h > 0.01 {
        with_alpha(theme.surface_hi, h * 0.85)
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, cr(7.0), bg);
    }
    let icon_col = if active {
        theme.accent
    } else if resp.hovered() {
        theme.text
    } else {
        theme.text_dim
    };
    paint_icon(ui.painter(), rect.shrink(size * 0.20), kind, icon_col, 1.5);
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, tooltip));
    resp.on_hover_text(tooltip)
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
    let font = FontId::proportional(12.5);
    let text_galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), theme.text);
    let icon_sz = 14.0;
    let pad_x = 10.0;
    let gap = if label.is_empty() { 0.0 } else { 6.0 };
    let w = pad_x * 2.0 + icon_sz + gap + text_galley.size().x;
    let h = 26.0;

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let hover = ui
        .ctx()
        .animate_bool_with_time(id, resp.hovered() || active, 0.12);
    let p = ui.painter();

    let (fill, border, fg) = match style {
        PillStyle::Primary => (
            theme.accent,
            theme.accent,
            if theme.dark {
                Color32::WHITE
            } else {
                theme.surface
            },
        ),
        PillStyle::Danger => (
            with_alpha(theme.danger, 0.16 + 0.14 * hover),
            with_alpha(theme.danger, 0.55),
            theme.danger,
        ),
        PillStyle::Subtle => {
            if active {
                (with_alpha(theme.accent, 0.22), theme.accent, theme.text)
            } else {
                (
                    with_alpha(theme.surface_hi, 0.65 + 0.35 * hover),
                    with_alpha(theme.stroke, 0.75 + 0.25 * hover),
                    if hover > 0.2 {
                        theme.text
                    } else {
                        theme.text_dim
                    },
                )
            }
        }
        PillStyle::Ghost => {
            if active {
                (
                    with_alpha(theme.accent, 0.18),
                    with_alpha(theme.accent, 0.5),
                    theme.text,
                )
            } else {
                (
                    with_alpha(theme.surface_hi, hover * 0.7),
                    Color32::TRANSPARENT,
                    if hover > 0.2 {
                        theme.text
                    } else {
                        theme.text_dim
                    },
                )
            }
        }
    };

    if fill != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(7), fill);
    }
    if border != Color32::TRANSPARENT {
        p.rect_stroke(
            rect,
            CornerRadius::same(7),
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
    }

    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.left() + pad_x, rect.center().y - icon_sz * 0.5),
        Vec2::splat(icon_sz),
    );
    paint_icon(
        p,
        icon_rect,
        kind,
        if active && matches!(style, PillStyle::Ghost | PillStyle::Subtle) {
            theme.accent
        } else {
            fg
        },
        1.45,
    );

    if !label.is_empty() {
        p.text(
            Pos2::new(icon_rect.right() + gap, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            font,
            fg,
        );
    }

    resp
}

pub fn sidebar_nav_row(ui: &mut Ui, id: Id, input: NavItem<'_>, theme: &Theme) -> Response {
    let NavItem {
        kind,
        label,
        trailing,
        active,
        indent,
    } = input;
    let w = ui.available_width().max(120.0);
    let h = 28.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let hover = ui
        .ctx()
        .animate_bool_with_time(id, resp.hovered() || active, 0.12);
    let p = ui.painter();

    let (fill, border) = if active {
        (
            with_alpha(theme.accent, 0.18),
            with_alpha(theme.accent, 0.45),
        )
    } else if hover > 0.01 {
        (
            with_alpha(theme.surface_hi, hover * 0.72),
            Color32::TRANSPARENT,
        )
    } else {
        (Color32::TRANSPARENT, Color32::TRANSPARENT)
    };

    if fill != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(7), fill);
    }
    if border != Color32::TRANSPARENT {
        p.rect_stroke(
            rect,
            CornerRadius::same(7),
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
    }

    let icon_sz = 14.0;
    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 8.0 + indent, rect.center().y - icon_sz * 0.5),
        Vec2::splat(icon_sz),
    );
    let icon_col = if active {
        theme.accent
    } else if resp.hovered() {
        theme.text
    } else {
        theme.text_dim
    };
    paint_icon(p, icon_rect, kind, icon_col, 1.45);

    let label_col = if active || resp.hovered() {
        theme.text
    } else {
        theme.text_dim
    };
    p.text(
        Pos2::new(icon_rect.right() + 7.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.5),
        label_col,
    );

    if let Some((metric_text, metric_col)) = trailing {
        p.text(
            Pos2::new(rect.right() - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            metric_text,
            FontId::monospace(11.0),
            metric_col,
        );
    }

    resp
}

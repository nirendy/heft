use super::super::TreeView;
use super::flows::FlowKind;
use super::layout::{BAR_WIDTH, LABEL_GAP, LINE_HEIGHT, Ribbon, Stage, label_span};
use crate::theme::{lerp_color, with_alpha};
use crate::tr;
use crate::widgets::cr;
use egui::text::{LayoutJob, TextWrapping};
use egui::{Color32, FontId, Galley, Mesh, Painter, Rect, Shape, Vec2, pos2};
use std::sync::Arc;

const LEAST_NAME_WIDTH: f32 = 48.0;

pub(super) struct Label {
    pub stage: usize,
    pub rect: Rect,
    name: Arc<Galley>,
    value: Option<Arc<Galley>>,
    lines: usize,
}

impl Label {
    pub fn paint(&self, painter: &Painter, origin: Vec2, color: Color32) {
        let place = self.rect.translate(origin);
        let line = |index: usize| place.top() + LINE_HEIGHT * (index as f32 + 0.5);
        let at =
            |x: f32, index: usize, galley: &Galley| pos2(x, line(index) - galley.size().y * 0.5);
        let name = at(place.left(), 0, &self.name);
        painter.galley(name, self.name.clone(), color);
        if let Some(value) = &self.value {
            let left = if self.lines == 1 {
                place.left() + self.name.size().x + LABEL_GAP
            } else {
                place.left()
            };
            let corner = at(left, self.lines - 1, value);
            painter.galley(corner, value.clone(), with_alpha(color, 0.78));
        }
    }
}

pub(super) fn labels(
    stages: &[Stage],
    painter: &Painter,
    input: &TreeView<'_>,
    height: f32,
) -> Vec<Label> {
    let font = FontId::proportional(11.5);
    let write = |text: String, width: f32| {
        let mut job = LayoutJob::simple_singleline(text, font.clone(), Color32::PLACEHOLDER);
        job.wrap = TextWrapping::truncate_at_width(width);
        painter.layout_job(job)
    };
    let visible = stages.iter().enumerate().filter_map(|(index, stage)| {
        let (lines, width) = (stage.label_lines, stage.label_width);
        if lines == 0 || width < LEAST_NAME_WIDTH * 0.5 {
            return None;
        }
        let busy = input.unused.busy().filter(|_| stage.parent.is_none());
        let (name, value) = match (busy, stage.flow.kind) {
            (Some(busy), _) => (tr!(cpu_busy).to_owned(), input.vtree.unit.format(busy)),
            (None, FlowKind::Unused) => (stage.flow.label.clone(), input.unused.value()),
            _ => {
                let value = input.vtree.unit.format(stage.flow.size);
                (stage.flow.label.clone(), value)
            }
        };
        let value = write(value, width);
        let beside = width - value.size().x - LABEL_GAP;
        let (name_width, value) = match lines {
            2 => (width, Some(value)),
            _ if beside >= LEAST_NAME_WIDTH => (beside, Some(value)),
            _ => (width, None),
        };
        let name = write(name, name_width);
        let value_width = value.as_ref().map_or(0.0, |value| value.size().x);
        let written = if lines == 1 && value.is_some() {
            name.size().x + LABEL_GAP + value_width
        } else {
            name.size().x.max(value_width)
        };
        let left = stage.bar.right() + LABEL_GAP;
        let span = label_span(stage.bar.center().y, lines, height);
        Some(Label {
            stage: index,
            rect: Rect::from_x_y_ranges(left..=left + written, span),
            name,
            value,
            lines,
        })
    });
    visible.collect()
}

pub(super) fn bar_strength(emphasis: f32) -> f32 {
    0.35 + 0.65 * emphasis
}

pub(super) fn ribbons(stages: &[Stage], emphasis: &[f32], painter: &Painter, origin: Vec2) {
    let mut mesh = Mesh::default();
    for (stage, &emphasis) in stages.iter().zip(emphasis) {
        let Some(ribbon) = &stage.ribbon else {
            continue;
        };
        append_ribbon(ribbon, &mut mesh, origin, 0.10 + 0.26 * emphasis);
        if stage.flow.kind == FlowKind::Unused {
            let left = ribbon.x.min - BAR_WIDTH;
            let source = Rect::from_x_y_ranges(left..=ribbon.x.min, ribbon.from);
            let color = with_alpha(stage.flow.color, bar_strength(emphasis));
            painter.rect_filled(source.translate(origin), cr(2.0), color);
        }
    }
    painter.add(Shape::mesh(mesh));
}

fn append_ribbon(ribbon: &Ribbon, mesh: &mut Mesh, origin: Vec2, opacity: f32) {
    const SOFT_EDGE: f32 = 1.0;
    const ROW: u32 = 4;
    let steps = ((ribbon.x.span() / 6.0) as u32).clamp(8, 64);
    let first = mesh.vertices.len() as u32;
    for step in 0..=steps {
        let along = step as f32 / steps as f32;
        let x = ribbon.x.min + ribbon.x.span() * along;
        let slice = ribbon.slice(along);
        let color = with_alpha(lerp_color(ribbon.from_color, ribbon.color, along), opacity);
        for (y, color) in [
            (slice.min - SOFT_EDGE, Color32::TRANSPARENT),
            (slice.min, color),
            (slice.max, color),
            (slice.max + SOFT_EDGE, Color32::TRANSPARENT),
        ] {
            mesh.colored_vertex(pos2(x, y) + origin, color);
        }
        if step > 0 {
            let here = first + step * ROW;
            for at in here..here + ROW - 1 {
                mesh.add_triangle(at - ROW, at - ROW + 1, at);
                mesh.add_triangle(at - ROW + 1, at + 1, at);
            }
        }
    }
}

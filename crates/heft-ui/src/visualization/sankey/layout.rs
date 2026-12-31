use super::super::TreeView;
use super::flows::{Flow, FlowKind, flows};
use crate::theme::Theme;
use egui::{Color32, Pos2, Rangef, Rect, Vec2};

pub(super) const BAR_WIDTH: f32 = 10.0;
pub(super) const LABEL_GAP: f32 = 6.0;
pub(super) const LINE_HEIGHT: f32 = 14.0;
const GAP: f32 = 8.0;
const SHARE_WITHOUT_GAPS: f32 = 0.72;
const LEAST_HEIGHT: f32 = 6.0;
const LEAST_COLUMN_WIDTH: f32 = 120.0;
const WIDEST_LAST_COLUMN: f32 = 220.0;
const MOST_COLUMNS: usize = 6;

#[derive(Clone, Copy, Debug)]
pub(super) struct Ribbon {
    pub x: Rangef,
    pub from: Rangef,
    pub to: Rangef,
    pub from_color: Color32,
    pub color: Color32,
}

#[derive(Clone, Debug)]
pub(super) struct Stage {
    pub flow: Flow,
    pub parent: Option<usize>,
    pub bar: Rect,
    pub ribbon: Option<Ribbon>,
    pub label_lines: usize,
    pub label_width: f32,
}

pub(super) fn layout(
    input: &TreeView<'_>,
    size: Vec2,
    previous: &[u64],
    theme: &Theme,
) -> Vec<Stage> {
    let whole = input.whole();
    if whole == 0 || size.x < 2.0 * BAR_WIDTH || size.y < LEAST_HEIGHT {
        return Vec::new();
    }
    let most_columns = ((size.x / LEAST_COLUMN_WIDTH) as usize).clamp(2, MOST_COLUMNS);
    let least_scale = size.y * SHARE_WITHOUT_GAPS / whole as f32;
    let least_amount = f64::from(LEAST_HEIGHT / least_scale);
    let columns = flows(input, most_columns, least_amount, previous, theme);
    let scale = columns
        .iter()
        .map(|column| (size.y - GAP * (column.len() - 1) as f32) / whole as f32)
        .fold(size.y / whole as f32, f32::min)
        .max(least_scale);
    let last_width = (size.x / columns.len() as f32).min(WIDEST_LAST_COLUMN);
    let steps = (columns.len() - 1).max(1) as f32;
    let step = (size.x - last_width) / steps;

    let mut stages: Vec<Stage> = Vec::with_capacity(columns.iter().map(Vec::len).sum());
    let mut parents = 0;
    for (depth, column) in columns.into_iter().enumerate() {
        let first = stages.len();
        let above = &stages[parents..first];
        let left = depth as f32 * step;
        let sources = sources(&column, above, whole as f32 * scale, size.y, scale);
        let spans = spans(&column, above, &sources, size.y, scale);
        let room = if depth as f32 >= steps {
            last_width
        } else {
            step
        };
        let label_width = room - BAR_WIDTH - 2.0 * LABEL_GAP;
        let is_selected = |flow: &Flow| input.selected_vid.map(FlowKind::Node) == Some(flow.kind);
        let selected = column.iter().position(is_selected);
        let label_lines = label_lines(&spans, selected, size.y);
        let placed: Vec<Stage> = column
            .into_iter()
            .enumerate()
            .map(|(index, flow)| {
                let parent = above.get(flow.parent);
                let ribbon = parent.map(|parent| Ribbon {
                    x: Rangef::new(parent.bar.right(), left),
                    from: sources[index],
                    to: spans[index],
                    from_color: if flow.kind == FlowKind::Unused {
                        flow.color
                    } else {
                        parent.flow.color
                    },
                    color: flow.color,
                });
                Stage {
                    parent: parent.map(|_| parents + flow.parent),
                    bar: Rect::from_x_y_ranges(left..=left + BAR_WIDTH, spans[index]),
                    ribbon,
                    label_lines: label_lines[index],
                    label_width,
                    flow,
                }
            })
            .collect();
        stages.extend(placed);
        parents = first;
    }
    stages
}

fn height_of(flow: &Flow, scale: f32) -> f32 {
    (flow.amount as f32 * scale).max(1.0)
}

fn sources(
    column: &[Flow],
    above: &[Stage],
    whole_height: f32,
    height: f32,
    scale: f32,
) -> Vec<Rangef> {
    let mut starts: Vec<f32> = above.iter().map(|parent| parent.bar.top()).collect();
    column
        .iter()
        .map(|flow| {
            let length = flow.amount as f32 * scale;
            let start = match starts.get_mut(flow.parent) {
                None => (height - whole_height) * 0.5,
                Some(_) if flow.kind == FlowKind::Unused => above[flow.parent].bar.bottom(),
                Some(start) => {
                    let from = *start;
                    *start += length;
                    from
                }
            };
            Rangef::new(start, start + length)
        })
        .collect()
}

fn spans(
    column: &[Flow],
    above: &[Stage],
    sources: &[Rangef],
    height: f32,
    scale: f32,
) -> Vec<Rangef> {
    if above.is_empty() {
        return sources
            .iter()
            .map(|source| Rangef::new(source.min, source.max.max(source.min + 1.0)))
            .collect();
    }
    let total: f32 = column.iter().map(|flow| height_of(flow, scale)).sum();
    let gaps = (column.len() - 1).max(1) as f32;
    let gap = ((height - total) / gaps).clamp(0.0, GAP);
    let mut spans: Vec<Rangef> = Vec::with_capacity(column.len());
    let mut next = 0.0_f32;
    let is_together = |a: &Flow, b: &Flow| {
        a.parent == b.parent && (b.kind != FlowKind::Unused || a.kind == b.kind)
    };
    for family in column.chunk_by(is_together) {
        let source = sources[spans.len()];
        let source_end = sources[spans.len() + family.len() - 1];
        let length: f32 = family
            .iter()
            .map(|flow| height_of(flow, scale))
            .sum::<f32>()
            + gap * (family.len() - 1) as f32;
        next = next.max((source.min + source_end.max - length) * 0.5);
        for flow in family {
            let end = next + height_of(flow, scale);
            spans.push(Rangef::new(next, end));
            next = end + gap;
        }
    }
    let mut limit = height;
    for span in spans.iter_mut().rev() {
        let excess = (span.max - limit).max(0.0);
        *span = Rangef::new(span.min - excess, span.max - excess);
        limit = span.min - gap;
    }
    spans
}

fn label_lines(spans: &[Rangef], selected: Option<usize>, height: f32) -> Vec<usize> {
    let mut lines = vec![0; spans.len()];
    let mut tallest_first: Vec<usize> = (0..spans.len()).collect();
    tallest_first.sort_by(|&a, &b| spans[b].span().total_cmp(&spans[a].span()));
    let mut taken: Vec<Rangef> = Vec::new();
    let others = tallest_first
        .into_iter()
        .filter(|&index| Some(index) != selected);
    for index in selected.into_iter().chain(others) {
        let count = if spans[index].span() >= 2.0 * LINE_HEIGHT {
            2
        } else {
            1
        };
        let place = label_span(spans[index].center(), count, height);
        let is_free = |other: &Rangef| place.min >= other.max - 0.5 || place.max <= other.min + 0.5;
        if taken.iter().all(is_free) {
            taken.push(place);
            lines[index] = count;
        }
    }
    lines
}

pub(super) fn label_span(center: f32, lines: usize, height: f32) -> Rangef {
    let half = lines as f32 * LINE_HEIGHT * 0.5;
    let center = center.min(height - half).max(half);
    Rangef::new(center - half, center + half)
}

impl Ribbon {
    pub fn slice(&self, along: f32) -> Rangef {
        let eased = along * along * (3.0 - 2.0 * along);
        let mix = |from: f32, to: f32| from + (to - from) * eased;
        Rangef::new(
            mix(self.from.min, self.to.min),
            mix(self.from.max, self.to.max),
        )
    }

    pub fn contains(&self, point: Pos2) -> bool {
        let length = self.x.span();
        length > 0.0
            && self.x.contains(point.x)
            && self
                .slice((point.x - self.x.min) / length)
                .expand(1.0)
                .contains(point.y)
    }
}

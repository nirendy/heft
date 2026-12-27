use chrono::{Local, TimeZone};
use egui::{
    Align2, Color32, CursorIcon, FontId, Id, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui,
    Vec2,
};
use heft_core::Resource;
use heft_core::resources::{MinuteSample, TelemetryHistory, TelemetrySnapshot};
use heft_ui::{PillStyle, Theme, cr, pill_button, tr, with_alpha};

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const LONGEST_LIVE_GAP_MS: i64 = 90_000;
const LONGEST_MINUTE_GAP_MS: i64 = 180_000;
const SHORTEST_WITH_AXES: f32 = 80.0;
const TIME_AXIS_HEIGHT: f32 = 16.0;
const VALUE_AXIS_WIDTH: f32 = 66.0;
const TIME_LABEL_WIDTH: f32 = 110.0;
const LEAST_RATE_SCALE: f32 = 10_000.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(in crate::views) enum Range {
    #[default]
    Live,
    Hour,
    SixHours,
    TwelveHours,
    Day,
}

impl Range {
    const ALL: [Self; 5] = [
        Self::Live,
        Self::Hour,
        Self::SixHours,
        Self::TwelveHours,
        Self::Day,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Live => tr!(live),
            Self::Hour => tr!(range_1h),
            Self::SixHours => tr!(range_6h),
            Self::TwelveHours => tr!(range_12h),
            Self::Day => tr!(range_24h),
        }
    }

    fn hours(self) -> Option<i64> {
        match self {
            Self::Live => None,
            Self::Hour => Some(1),
            Self::SixHours => Some(6),
            Self::TwelveHours => Some(12),
            Self::Day => Some(24),
        }
    }

    fn needs(self) -> i64 {
        match self {
            Self::Live => 0,
            Self::Hour => 5 * MINUTE_MS,
            Self::SixHours => HOUR_MS,
            Self::TwelveHours => 6 * HOUR_MS,
            Self::Day => 12 * HOUR_MS,
        }
    }

    fn recorded(history: &TelemetryHistory) -> usize {
        let at = |minute: Option<&MinuteSample>| minute.map_or(0, |minute| minute.timestamp_ms);
        let span = at(history.minutes().next_back()) - at(history.minutes().next());
        let filled = |range: &&Self| range.needs() <= span;
        Self::ALL.iter().take_while(filled).count()
    }

    pub(in crate::views) fn choose(ui: &mut Ui, history: &TelemetryHistory, theme: &Theme) -> Self {
        let recorded = &Self::ALL[..Self::recorded(history)];
        if recorded.len() < 2 {
            return Self::Live;
        }
        let key = Id::unique("chart_range");
        let remembered: Self = ui.data(|data| data.get_temp(key)).unwrap_or_default();
        let mut chosen = if recorded.contains(&remembered) {
            remembered
        } else {
            recorded[recorded.len() - 1]
        };
        ui.spacing_mut().item_spacing.x = 2.0;
        for range in recorded.iter().rev() {
            let id = ui.scope_id().with(range);
            let (active, style) = (*range == chosen, PillStyle::Ghost);
            let pill = pill_button(ui, id, range.label(), active, style, theme);
            if pill.on_hover_text(tr!(range_hint)).clicked() {
                chosen = *range;
                ui.data_mut(|data| data.insert_temp(key, chosen));
            }
        }
        chosen
    }

    fn longest_gap(self) -> i64 {
        match self {
            Self::Live => LONGEST_LIVE_GAP_MS,
            _ => LONGEST_MINUTE_GAP_MS,
        }
    }

    fn time(self, timestamp_ms: i64) -> String {
        let format = match self {
            Self::Live => tr!(h_m_s),
            _ => tr!(h_m),
        };
        Local
            .timestamp_millis_opt(timestamp_ms)
            .single()
            .map(|time| time.format(format).to_string())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::views) enum Scale {
    Percent,
    BytesPerSecond,
}

impl Scale {
    fn highest(self, lines: &[Vec<Point>]) -> f32 {
        match self {
            Self::Percent => 100.0,
            Self::BytesPerSecond => lines
                .iter()
                .flatten()
                .map(|point| point.value * 1.1)
                .fold(LEAST_RATE_SCALE, f32::max),
        }
    }

    fn format(self, value: f32) -> String {
        match self {
            Self::Percent => format!(tr!(meter_pct_fmt), value),
            Self::BytesPerSecond => Resource::Network.unit().format(value as u64),
        }
    }
}

pub(in crate::views) struct Series {
    pub color: Color32,
    pub live: fn(&TelemetrySnapshot) -> Option<f32>,
    pub minute: fn(&MinuteSample) -> Option<f32>,
}

pub(in crate::views) struct Timeline {
    series: Vec<Series>,
    scale: Scale,
    pinned: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
struct Point {
    at: i64,
    value: f32,
}

impl Series {
    fn points(&self, history: &TelemetryHistory, range: Range) -> Vec<Point> {
        let point = |at, value: Option<f32>| {
            let value = value.filter(|value| value.is_finite())?;
            Some(Point { at, value })
        };
        let latest = history.latest().map_or(0, |sample| sample.timestamp_ms);
        match range.hours() {
            Some(hours) => history
                .minutes()
                .filter(|minute| minute.timestamp_ms >= latest - hours * HOUR_MS)
                .filter_map(|minute| point(minute.timestamp_ms, (self.minute)(minute)))
                .collect(),
            None => history
                .iter()
                .filter_map(|sample| point(sample.timestamp_ms, (self.live)(sample)))
                .collect(),
        }
    }
}

impl Timeline {
    pub(in crate::views) fn percent(series: Series) -> Self {
        Self {
            series: vec![series],
            scale: Scale::Percent,
            pinned: None,
        }
    }

    pub(in crate::views) fn rates(series: [Series; 2]) -> Self {
        Self {
            series: series.into(),
            scale: Scale::BytesPerSecond,
            pinned: None,
        }
    }

    pub(in crate::views) fn pinned_at(self, pinned: Option<i64>) -> Self {
        Self { pinned, ..self }
    }

    pub(in crate::views) fn show(
        &self,
        ui: &mut Ui,
        height: f32,
        history: &TelemetryHistory,
        range: Range,
        theme: &Theme,
    ) -> Option<i64> {
        let has_axes = height >= SHORTEST_WITH_AXES;
        let size = Vec2::new(ui.available_width(), height);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let area = if has_axes {
            Rect::from_min_max(
                Pos2::new(rect.left() + VALUE_AXIS_WIDTH, rect.top()),
                Pos2::new(rect.right(), rect.bottom() - TIME_AXIS_HEIGHT),
            )
        } else {
            rect
        };
        painter.rect(
            area,
            cr(6.0),
            theme.bg_bottom,
            Stroke::new(1.0_f32, theme.stroke),
            egui::StrokeKind::Inside,
        );
        let lines: Vec<Vec<Point>> = self
            .series
            .iter()
            .map(|series| series.points(history, range))
            .collect();
        let times = || lines.iter().flatten().map(|point| point.at);
        let (Some(first), Some(last)) = (times().min(), times().max()) else {
            waiting(&painter, area, theme);
            return None;
        };
        if first == last {
            waiting(&painter, area, theme);
            return None;
        }

        let highest = self.scale.highest(&lines);
        let plot = area.shrink2(Vec2::new(2.0, 4.0));
        let span = (last - first) as f64;
        for share in [0.25, 0.5, 0.75] {
            let y = egui::lerp(plot.bottom()..=plot.top(), share);
            let line = Stroke::new(0.8_f32, with_alpha(theme.stroke, 0.55));
            painter.hline(area.x_range().shrink(1.0), y, line);
        }
        if has_axes {
            self.label_axes(&painter, rect, plot, highest, theme);
            label_times(
                &painter,
                rect,
                area,
                |share| range.time(first + (span * share) as i64),
                theme,
            );
        }

        let place = |point: &Point| {
            let across = ((point.at - first) as f64 / span) as f32;
            let up = (point.value / highest).clamp(0.0, 1.0);
            Pos2::new(
                egui::lerp(plot.x_range(), across),
                egui::lerp(plot.bottom()..=plot.top(), up),
            )
        };
        for (series, points) in self.series.iter().zip(&lines) {
            for run in points.chunk_by(|a, b| b.at - a.at <= range.longest_gap()) {
                let line = run.iter().map(place).collect();
                paint_run(&painter, line, plot.bottom(), series.color);
            }
        }
        let mark = |at: i64, color| {
            let across = ((at - first) as f64 / span) as f32;
            if (0.0..=1.0).contains(&across) {
                let x = egui::lerp(plot.x_range(), across);
                painter.vline(x, area.y_range().shrink(2.0), Stroke::new(1.5_f32, color));
            }
        };
        if let Some(pinned) = self.pinned {
            mark(pinned, theme.warn);
        }

        let pointer = response.hover_pos().filter(|at| area.contains(*at))?;
        let distance = |point: &&Point| (place(point).x - pointer.x).abs();
        let nearest = lines
            .iter()
            .flatten()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))?
            .at;
        mark(nearest, theme.text_faint);
        let mut told = vec![range.time(nearest)];
        for (series, points) in self.series.iter().zip(&lines) {
            if let Some(point) = points.iter().find(|point| point.at == nearest) {
                painter.circle_filled(place(point), 3.0, series.color);
                told.push(self.scale.format(point.value));
            }
        }
        let used = response.clicked() || response.dragged();
        response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text_at_pointer(told.join(" · "));
        used.then_some(nearest)
    }

    fn label_axes(&self, painter: &Painter, rect: Rect, plot: Rect, highest: f32, theme: &Theme) {
        for (share, align) in [
            (0.0, Align2::RIGHT_BOTTOM),
            (0.5, Align2::RIGHT_CENTER),
            (1.0, Align2::RIGHT_TOP),
        ] {
            let y = egui::lerp(plot.bottom()..=plot.top(), share);
            painter.text(
                Pos2::new(rect.left() + VALUE_AXIS_WIDTH - 8.0, y),
                align,
                self.scale.format(highest * share),
                FontId::proportional(10.5),
                theme.text_faint,
            );
        }
    }
}

fn label_times(
    painter: &Painter,
    rect: Rect,
    area: Rect,
    time_at: impl Fn(f64) -> String,
    theme: &Theme,
) {
    let labels = ((area.width() / TIME_LABEL_WIDTH) as usize).clamp(2, 5);
    for label in 0..labels {
        let share = label as f64 / (labels - 1) as f64;
        let align = match label {
            0 => Align2::LEFT_BOTTOM,
            _ if label + 1 == labels => Align2::RIGHT_BOTTOM,
            _ => Align2::CENTER_BOTTOM,
        };
        painter.text(
            Pos2::new(egui::lerp(area.x_range(), share as f32), rect.bottom()),
            align,
            time_at(share),
            FontId::proportional(10.5),
            theme.text_faint,
        );
    }
}

fn waiting(painter: &Painter, rect: Rect, theme: &Theme) {
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        tr!(collecting_samples),
        FontId::proportional(11.5),
        theme.text_dim,
    );
}

fn paint_run(painter: &Painter, line: Vec<Pos2>, base: f32, color: Color32) {
    if let [only] = line.as_slice() {
        painter.vline(only.x, only.y..=base, Stroke::new(1.5_f32, color));
        return;
    }
    let mut mesh = Mesh::default();
    for point in &line {
        mesh.colored_vertex(*point, with_alpha(color, 0.32));
        mesh.colored_vertex(Pos2::new(point.x, base), with_alpha(color, 0.02));
    }
    for index in 0..line.len().saturating_sub(1) as u32 {
        let first = index * 2;
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 3, first + 2);
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(line, Stroke::new(1.6_f32, color)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ranges_with_recorded_history_are_offered() {
        let recorded = |minutes: i64| {
            let mut history = TelemetryHistory::new(2);
            for minute in [0, minutes] {
                history.push(TelemetrySnapshot {
                    timestamp_ms: minute * MINUTE_MS,
                    ..Default::default()
                });
            }
            Range::recorded(&history)
        };
        assert_eq!([0, 10, 90, 800].map(recorded), [1, 2, 3, 5]);
    }
}

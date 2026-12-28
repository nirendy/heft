use chrono::{Local, TimeZone};
use egui::{Align2, Color32, CursorIcon, FontId, Id, Painter, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use heft_core::Resource;
use heft_core::resources::{MinuteSample, TelemetryHistory, TelemetrySnapshot};
use heft_ui::{PillStyle, Theme, cr, paint_filled_line, pill_button, tr, with_alpha};

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const LONGEST_LIVE_GAP_MS: i64 = 90_000;
const LONGEST_MINUTE_GAP_MS: i64 = 180_000;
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
        }
    }

    pub(in crate::views) fn rates(series: [Series; 2]) -> Self {
        Self {
            series: series.into(),
            scale: Scale::BytesPerSecond,
        }
    }

    pub(in crate::views) fn show(
        &self,
        ui: &mut Ui,
        height: f32,
        history: &TelemetryHistory,
        range: Range,
        theme: &Theme,
    ) -> bool {
        let size = Vec2::new(ui.available_width(), height);
        let (area, response) = ui.allocate_exact_size(size, Sense::click());
        let painter = ui.painter_at(area);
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
            return false;
        };
        if first == last {
            waiting(&painter, area, theme);
            return false;
        }

        let highest = self.scale.highest(&lines);
        let plot = area.shrink2(Vec2::new(2.0, 4.0));
        let span = (last - first) as f64;
        for share in [0.25, 0.5, 0.75] {
            let y = egui::lerp(plot.bottom()..=plot.top(), share);
            let line = Stroke::new(0.8_f32, with_alpha(theme.stroke, 0.55));
            painter.hline(area.x_range().shrink(1.0), y, line);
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
        let pointer = response.hover_pos().filter(|at| area.contains(*at));
        let Some(pointer) = pointer else {
            return false;
        };
        let distance = |point: &&Point| (place(point).x - pointer.x).abs();
        let points = lines.iter().flatten();
        let nearest = points.min_by(|a, b| distance(a).total_cmp(&distance(b)));
        let Some(Point { at: nearest, .. }) = nearest.copied() else {
            return false;
        };
        let across = ((nearest - first) as f64 / span) as f32;
        painter.vline(
            egui::lerp(plot.x_range(), across),
            area.y_range().shrink(2.0),
            Stroke::new(1.5_f32, theme.text_faint),
        );
        let mut told = vec![range.time(nearest)];
        for (series, points) in self.series.iter().zip(&lines) {
            if let Some(point) = points.iter().find(|point| point.at == nearest) {
                painter.circle_filled(place(point), 3.0, series.color);
                told.push(self.scale.format(point.value));
            }
        }
        response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text_at_pointer(told.join(" · "))
            .clicked()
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
    let stroke = Stroke::new(1.6_f32, color);
    paint_filled_line(painter, line, base, stroke, [0.32, 0.02]);
}

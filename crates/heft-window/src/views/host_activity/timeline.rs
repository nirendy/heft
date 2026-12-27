use chrono::{Local, TimeZone};
use egui::{
    Align, Align2, Color32, FontId, Id, Layout, Mesh, Painter, Pos2, Rect, RichText, Sense, Shape,
    Stroke, Ui, Vec2,
};
use heft_core::Resource;
use heft_core::resources::{MinuteSample, TelemetryHistory, TelemetrySnapshot};
use heft_ui::{PillStyle, Theme, card, pill_button, tr, with_alpha};

const HOUR_MS: i64 = 3_600_000;
const LONGEST_LIVE_GAP_MS: i64 = 90_000;
const LONGEST_MINUTE_GAP_MS: i64 = 180_000;
const CHART_HEIGHT: f32 = 190.0;
const TIME_AXIS_HEIGHT: f32 = 20.0;
const VALUE_AXIS_WIDTH: f32 = 72.0;
const TIME_LABEL_WIDTH: f32 = 110.0;
const LEAST_RATE_SCALE: f32 = 10_000.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
enum Range {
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
            Self::Hour => tr!(module_range_1h),
            Self::SixHours => tr!(module_range_6h),
            Self::TwelveHours => tr!(module_range_12h),
            Self::Day => tr!(module_range_24h),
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
pub(super) enum Scale {
    Percent,
    Celsius,
    BytesPerSecond,
}

impl Scale {
    fn highest(self, points: &[Point]) -> f32 {
        let least = match self {
            Self::Percent => return 100.0,
            Self::Celsius => 100.0,
            Self::BytesPerSecond => LEAST_RATE_SCALE,
        };
        points.iter().map(|point| point.value).fold(least, f32::max)
    }

    fn format(self, value: f32) -> String {
        match self {
            Self::Percent => format!(tr!(module_pct_fmt), value),
            Self::Celsius => format!(tr!(popup_temperature_fmt), value),
            Self::BytesPerSecond => Resource::Network.unit().format(value as u64),
        }
    }
}

pub(super) struct Timeline {
    pub title: &'static str,
    pub live: fn(&TelemetrySnapshot) -> Option<f32>,
    pub minute: fn(&MinuteSample) -> Option<f32>,
    pub scale: Scale,
    pub color: Color32,
}

#[derive(Debug, Clone, Copy)]
struct Point {
    at: i64,
    value: f32,
}

impl Timeline {
    fn points(&self, history: &TelemetryHistory, range: Range) -> Vec<Point> {
        let point = |at, value: Option<f32>| {
            let value = value.filter(|value| value.is_finite())?;
            Some(Point { at, value })
        };
        let mut points: Vec<Point> = match (range.hours(), history.latest()) {
            (Some(hours), Some(latest)) => {
                let start = latest.timestamp_ms - hours * HOUR_MS;
                history
                    .minutes()
                    .filter(|minute| minute.timestamp_ms >= start)
                    .filter_map(|minute| point(minute.timestamp_ms, (self.minute)(minute)))
                    .collect()
            }
            _ => history
                .iter()
                .filter_map(|sample| point(sample.timestamp_ms, (self.live)(sample)))
                .collect(),
        };
        points.sort_by_key(|point| point.at);
        points
    }

    pub(super) fn show(&self, ui: &mut Ui, history: &TelemetryHistory, theme: &Theme) {
        let range = self.choose_range(ui, theme);
        let points = self.points(history, range);
        card(ui, theme, |ui| self.plot(ui, &points, range, theme));
        ui.add_space(10.0);
    }

    fn choose_range(&self, ui: &mut Ui, theme: &Theme) -> Range {
        let key = Id::unique("host_activity_range");
        let mut chosen = ui.data(|data| data.get_temp(key)).unwrap_or_default();
        ui.horizontal(|ui| {
            let title = RichText::new(self.title).size(13.5).strong();
            ui.label(title.color(theme.text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for range in Range::ALL.into_iter().rev() {
                    let id = ui.scope_id().with(range);
                    let active = range == chosen;
                    let style = PillStyle::Ghost;
                    if pill_button(ui, id, range.label(), active, style, theme).clicked() {
                        chosen = range;
                    }
                }
            });
        });
        ui.data_mut(|data| data.insert_temp(key, chosen));
        chosen
    }

    fn plot(&self, ui: &mut Ui, points: &[Point], range: Range, theme: &Theme) {
        let size = Vec2::new(ui.available_width(), CHART_HEIGHT + TIME_AXIS_HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        let painter = ui.painter_at(rect);
        let area = Rect::from_min_max(
            Pos2::new(rect.left() + VALUE_AXIS_WIDTH, rect.top() + 6.0),
            Pos2::new(rect.right() - 2.0, rect.bottom() - TIME_AXIS_HEIGHT),
        );
        let font = FontId::proportional(10.5);
        let (Some(first), Some(last)) = (points.first(), points.last()) else {
            waiting(&painter, rect, theme);
            return;
        };
        if first.at == last.at {
            waiting(&painter, rect, theme);
            return;
        }

        let highest = self.scale.highest(points);
        for step in 0..=4 {
            let share = step as f32 / 4.0;
            let y = egui::lerp(area.bottom()..=area.top(), share);
            let line = Stroke::new(0.8_f32, with_alpha(theme.stroke, 0.6));
            painter.hline(area.x_range(), y, line);
            painter.text(
                Pos2::new(area.left() - 8.0, y),
                Align2::RIGHT_CENTER,
                self.scale.format(highest * share),
                font.clone(),
                theme.text_faint,
            );
        }
        let span = (last.at - first.at) as f64;
        let labels = ((area.width() / TIME_LABEL_WIDTH) as usize).clamp(2, 5);
        for label in 0..labels {
            let share = label as f64 / (labels - 1) as f64;
            let align = match label {
                0 => Align2::LEFT_BOTTOM,
                _ if label + 1 == labels => Align2::RIGHT_BOTTOM,
                _ => Align2::CENTER_BOTTOM,
            };
            painter.text(
                Pos2::new(area.left() + area.width() * share as f32, rect.bottom()),
                align,
                range.time(first.at + (span * share) as i64),
                font.clone(),
                theme.text_faint,
            );
        }

        let place = |point: &Point| {
            let across = ((point.at - first.at) as f64 / span) as f32;
            let up = (point.value / highest).clamp(0.0, 1.0);
            Pos2::new(
                area.left() + area.width() * across,
                area.bottom() - area.height() * up,
            )
        };
        for run in points.chunk_by(|a, b| b.at - a.at <= range.longest_gap()) {
            let line = run.iter().map(place).collect();
            paint_run(&painter, line, area.bottom(), self.color);
        }

        let Some(pointer) = response
            .hover_pos()
            .filter(|pointer| area.contains(*pointer))
        else {
            return;
        };
        let distance = |point: &Point| (place(point).x - pointer.x).abs();
        let nearest = points
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)));
        if let Some(point) = nearest {
            let marker = place(point);
            let line = Stroke::new(1.0_f32, theme.text_faint);
            painter.vline(marker.x, area.y_range(), line);
            painter.circle_filled(marker, 3.5, self.color);
            let (value, time) = (self.scale.format(point.value), range.time(point.at));
            response.on_hover_text_at_pointer(format!(tr!(activity_pair_fmt), value, time));
        }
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
        mesh.colored_vertex(*point, with_alpha(color, 0.85));
        mesh.colored_vertex(Pos2::new(point.x, base), with_alpha(color, 0.4));
    }
    for index in 0..line.len().saturating_sub(1) as u32 {
        let first = index * 2;
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 3, first + 2);
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(line, Stroke::new(1.0_f32, color)));
}

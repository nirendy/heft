use crate::activity_bar::{ActivityBar, ActivityRange, Averaging, Chosen, LinePoint};
use crate::time_bar::Span;
use crate::views::time_bar::{Scale, note, paint_dates};
use chrono::{DateTime, Local, TimeZone};
use egui::{
    Align, Align2, Color32, CursorIcon, FontId, Layout, Mesh, Painter, Pos2, Rect, Response,
    RichText, Sense, Shape, Stroke, Ui, Vec2,
};
use heft_application::{ComparedWith, Drift, Patterns, UnusualStretch, UsualHour};
use heft_core::format::{format_bytes, format_pct};
use heft_core::resources::{TelemetryHistory, TelemetrySnapshot};
use heft_core::{Load, Resource};
use heft_ui::{PillStyle, Theme, card, cr, pill_button, tr, with_alpha};
use std::ops::Range;

const PLOT_HEIGHT: f32 = 84.0;
const LABELS_HEIGHT: f32 = 18.0;
const SIDE_MARGIN: f32 = 10.0;
const LABEL_WIDTH: f32 = 70.0;
const REACH: f32 = 10.0;
const HEADROOM: f64 = 1.15;
const LEAST_CPU: f64 = 1_000.0;
const LEAST_TRAFFIC: f64 = 100_000.0;
const MOST_UNUSUAL: usize = 3;
const HOUR_MS: i64 = 3_600_000;
const TIME_STEPS_MS: [i64; 11] = [
    HOUR_MS / 60,
    HOUR_MS / 30,
    HOUR_MS / 12,
    HOUR_MS / 6,
    HOUR_MS / 4,
    HOUR_MS / 2,
    HOUR_MS,
    2 * HOUR_MS,
    3 * HOUR_MS,
    6 * HOUR_MS,
    12 * HOUR_MS,
];

pub struct ActivityBarView<'a> {
    pub resource: Resource,
    pub live: &'a TelemetryHistory,
    pub now: &'a TelemetrySnapshot,
    pub now_ms: i64,
}

struct Plot {
    scale: Scale,
    highest: f64,
}

impl Plot {
    fn at(&self, at_ms: i64, amount: f64) -> Pos2 {
        let up = (amount / self.highest).clamp(0.0, 1.0) as f32;
        let area = self.scale.area;
        Pos2::new(self.scale.x(at_ms), area.bottom() - area.height() * up)
    }
}

impl ActivityBarView<'_> {
    pub fn show(
        self,
        ui: &mut Ui,
        bar: &mut ActivityBar,
        averaging: &mut Averaging,
        theme: &Theme,
    ) {
        card(ui, theme, |ui| {
            self.header(ui, bar, averaging, theme);
            ui.add_space(4.0);
            self.plot(ui, bar, *averaging, theme);
            self.explanation(ui, bar, theme);
        });
    }

    fn header(&self, ui: &mut Ui, bar: &mut ActivityBar, averaging: &mut Averaging, theme: &Theme) {
        ui.horizontal(|ui| {
            let title = RichText::new(self.resource.label()).size(13.0).strong();
            ui.label(title.color(theme.text));
            if bar.chosen().is_none() {
                let now = RichText::new(self.use_now())
                    .size(12.0)
                    .color(theme.text_dim);
                ui.label(now).on_hover_text(self.machine());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let label = format!(tr!(average_over_fmt), length = averaging_label(*averaging));
                ui.menu_button(label, |ui| {
                    for choice in Averaging::ALL {
                        let label = averaging_label(choice);
                        if ui.selectable_label(*averaging == choice, label).clicked() {
                            *averaging = choice;
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text(tr!(average_over_hint));
                for range in ActivityRange::ALL.into_iter().rev() {
                    let id = ui.scope_id().with(range);
                    let is_active = bar.range == range;
                    let label = range_label(range);
                    if pill_button(ui, id, label, is_active, PillStyle::Ghost, theme).clicked() {
                        bar.range = range;
                    }
                }
            });
        });
    }

    fn use_now(&self) -> String {
        let now = self.now;
        match self.resource {
            Resource::Cpu => {
                let [minute, five, fifteen] = now.cpu.load_avg;
                format!(
                    tr!(cpu_now_fmt),
                    used = format_pct(now.cpu.total_pct),
                    minute = minute,
                    five = five,
                    fifteen = fifteen
                )
            }
            Resource::Network => {
                let traffic = now.network.unwrap_or_default();
                let unit = self.resource.unit();
                let down = unit.format(traffic.received_per_sec);
                let up = unit.format(traffic.sent_per_sec);
                format!(tr!(network_down_up_fmt), down = down, up = up)
            }
            Resource::Memory | Resource::Disk => format!(
                tr!(memory_now_fmt),
                used = format_bytes(now.memory.used_bytes),
                total = format_bytes(now.memory.total_bytes),
                share = format_pct(now.memory.used_pct())
            ),
        }
    }

    fn machine(&self) -> String {
        let host = &self.now.host;
        format!(tr!(cores_fmt), host.label, host.cpu_brand, host.core_count)
    }

    fn plot(&self, ui: &mut Ui, bar: &mut ActivityBar, averaging: Averaging, theme: &Theme) {
        let size = Vec2::new(ui.available_width(), PLOT_HEIGHT + LABELS_HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let area = Rect::from_min_max(
            rect.min + Vec2::new(SIDE_MARGIN, 2.0),
            Pos2::new(rect.right() - SIDE_MARGIN, rect.top() + PLOT_HEIGHT),
        );
        let line = bar.line(self.resource, averaging, self.live, self.now_ms);
        let span = bar.range.until(self.now_ms);
        let scale = Scale { span, area };
        let shows_usual = !matches!(bar.range, ActivityRange::Year);
        let usual = bar.history.patterns.usual.as_slice();
        let usual = if shows_usual { usual } else { &[] };
        let plot = Plot {
            highest: self.highest(&line, usual, span),
            scale,
        };
        let painter = ui.painter_at(rect);
        let pointer = response.hover_pos();

        paint_frame(&painter, &plot, self.resource, theme);
        self.paint_usual(&painter, &plot, usual, theme);
        self.paint_unusual(&painter, &plot, bar, theme);
        paint_selection(&painter, &plot, bar, pointer, theme);
        let color = self.color(theme);
        for run in &line {
            if averaging != Averaging::Off && bar.range <= ActivityRange::Day {
                paint_raw(&painter, &plot, run, color);
            }
            paint_line(&painter, &plot, run, color);
        }
        if line.is_empty() {
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                tr!(no_activity_yet),
                FontId::proportional(11.5),
                theme.text_dim,
            );
        }
        paint_times(&painter, &plot.scale, rect.bottom(), theme);
        if bar.drag_from.is_none()
            && let Some(at) = pointer
        {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            paint_pointer(&painter, &plot, at, theme);
            let hint = self.hint(&line, usual, plot.scale.time(at.x), span);
            response.clone().on_hover_text_at_pointer(hint);
        }
        self.follow_pointer(&response, bar, &plot.scale);
    }

    fn color(&self, theme: &Theme) -> Color32 {
        match self.resource {
            Resource::Cpu => theme.accent,
            Resource::Network => theme.ok,
            Resource::Memory | Resource::Disk => theme.accent2,
        }
    }

    fn highest(&self, line: &[Vec<LinePoint>], usual: &[UsualHour], span: Span) -> f64 {
        let used = line.iter().flatten().map(|point| point.amount);
        let usual = usual.iter().filter(|hour| span.contains(hour.at_ms));
        let usual = usual.map(|hour| hour.high.of(self.resource) as f64);
        let highest = used.chain(usual).fold(0.0, f64::max) * HEADROOM;
        match self.resource {
            Resource::Cpu => highest.clamp(LEAST_CPU, 10_000.0),
            Resource::Network => highest.max(LEAST_TRAFFIC),
            Resource::Memory | Resource::Disk => {
                highest.clamp(1.0, self.now.memory.total_bytes.max(1) as f64)
            }
        }
    }

    fn paint_usual(&self, painter: &Painter, plot: &Plot, usual: &[UsualHour], theme: &Theme) {
        let near = usual.iter().filter(|hour| {
            let span = plot.scale.span;
            (span.from - 2 * HOUR_MS..=span.to + 2 * HOUR_MS).contains(&hour.at_ms)
        });
        let near: Vec<_> = near.collect();
        let fill = with_alpha(theme.text_dim, 0.16);
        for run in near.chunk_by(|a, b| b.at_ms - a.at_ms <= 2 * HOUR_MS) {
            let half = HOUR_MS / 2;
            let first = run.first().map(|hour| (hour.at_ms - half, *hour));
            let last = run.last().map(|hour| (hour.at_ms + half, *hour));
            let middle = run.iter().map(|hour| (hour.at_ms, *hour));
            let edges = first.into_iter().chain(middle).chain(last);
            let edges = edges.map(|(at_ms, hour)| {
                let amount = |load: Load| load.of(self.resource) as f64;
                let low = plot.at(at_ms, amount(hour.low));
                (plot.at(at_ms, amount(hour.high)), low)
            });
            paint_strip(painter, &edges.collect::<Vec<_>>(), fill, fill);
        }
    }

    fn paint_unusual(&self, painter: &Painter, plot: &Plot, bar: &ActivityBar, theme: &Theme) {
        let area = plot.scale.area;
        for stretch in bar.unusual(self.resource) {
            let from = plot.scale.x(stretch.during.start).max(area.left());
            let to = plot.scale.x(stretch.during.end).min(area.right());
            if to <= from {
                continue;
            }
            let band = Rect::from_x_y_ranges(from..=to.max(from + 2.0), area.y_range());
            painter.rect_filled(band, cr(2.0), with_alpha(theme.warn, 0.22));
            painter.hline(band.x_range(), band.top(), Stroke::new(2.0_f32, theme.warn));
        }
    }

    fn follow_pointer(&self, response: &Response, bar: &mut ActivityBar, scale: &Scale) {
        if response.drag_started_by(egui::PointerButton::Primary) {
            let pressed = response.ctx.input(|i| i.pointer.press_origin());
            bar.drag_from = pressed.map(|at| scale.time(at.x));
        }
        let at = response.interact_pointer_pos().map(|at| at.x);
        if response.drag_stopped() {
            if let Some((from, x)) = bar.drag_from.take().zip(at) {
                bar.choose(Some(Span::between(from, scale.time(x))));
            }
        } else if response.clicked()
            && let Some(x) = at
        {
            if scale.x(self.now_ms) - x <= REACH {
                bar.choose(None);
            } else {
                bar.click(scale.time(x), self.resource);
            }
        }
    }

    fn hint(&self, line: &[Vec<LinePoint>], usual: &[UsualHour], at_ms: i64, span: Span) -> String {
        let nearest = line.iter().flatten();
        let nearest = nearest.min_by_key(|point| (point.at_ms - at_ms).abs());
        let near = span.length() / 50;
        let Some(point) = nearest.filter(|point| (point.at_ms - at_ms).abs() <= near) else {
            return format!("{}\n{}", moment(at_ms, span), tr!(not_recorded));
        };
        let unit = self.resource.unit();
        let when = moment(point.at_ms, span);
        let used = unit.format(point.amount as u64);
        let raw = unit.format(point.raw as u64);
        let mut hint = if span.length() < HOUR_MS {
            format!(tr!(use_at_moment_fmt), when = when, used = used, raw = raw)
        } else {
            format!(tr!(use_then_fmt), when = when, used = used, peak = raw)
        };
        let usual = usual
            .iter()
            .find(|hour| (hour.at_ms - at_ms).abs() <= HOUR_MS / 2);
        if let Some(usual) = usual {
            hint.push('\n');
            hint.push_str(&format!(
                tr!(usual_range_fmt),
                low = unit.format(usual.low.of(self.resource)),
                high = unit.format(usual.high.of(self.resource))
            ));
        }
        hint
    }

    fn explanation(&self, ui: &mut Ui, bar: &mut ActivityBar, theme: &Theme) {
        if let Some(chosen) = bar.chosen() {
            let title = stretch_text(&(chosen.span.from..chosen.span.to));
            let details = self.explain(chosen);
            note(ui, &title, &details, theme, |ui| {
                let id = ui.scope_id().with("activity_bar_now");
                if pill_button(ui, id, tr!(back_to_now), false, PillStyle::Subtle, theme).clicked()
                {
                    bar.choose(None);
                }
            });
            return;
        }
        let patterns = &bar.history.patterns;
        if patterns.days < Patterns::LEAST_DAYS {
            let text = format!(
                tr!(learning_usual_fmt),
                days = patterns.days,
                needed = Patterns::LEAST_DAYS
            );
            ui.label(faint(&text, theme));
            return;
        }
        let mut opened = None;
        ui.horizontal_wrapped(|ui| {
            let unusual: Vec<_> = bar.unusual(self.resource).take(MOST_UNUSUAL).collect();
            if unusual.is_empty() {
                ui.label(faint(tr!(nothing_unusual), theme));
            } else {
                ui.label(faint(tr!(unusual), theme));
            }
            for stretch in unusual {
                let button = RichText::new(unusual_label(stretch)).size(12.0);
                let button = ui.button(button.color(theme.warn));
                if button.on_hover_text(self.unusual_hint(stretch)).clicked() {
                    opened = Some(stretch.during.clone());
                }
            }
            let drifts = patterns.drifts.iter();
            let drifts: Vec<_> = drifts
                .filter(|drift| drift.resource == self.resource)
                .collect();
            if !drifts.is_empty() {
                ui.label(faint(tr!(growing), theme))
                    .on_hover_text(tr!(growing_hint));
            }
            for drift in drifts {
                let button = RichText::new(self.drift_label(drift)).size(12.0);
                let button = ui.button(button.color(theme.warn));
                if button.on_hover_text(tr!(growing_hint)).clicked() {
                    opened = Some(drift.during.clone());
                }
            }
        });
        if let Some(during) = opened {
            bar.show_stretch(&during, self.now_ms);
        }
    }

    fn unusual_hint(&self, stretch: &UnusualStretch) -> String {
        let unit = self.resource.unit();
        let mut hint = format!(
            tr!(unusual_hint_fmt),
            used = unit.format(stretch.average),
            usual = unit.format(stretch.usual_high)
        );
        if let Some(app) = &stretch.app {
            hint.push('\n');
            hint.push_str(&format!(
                tr!(mostly_usually_fmt),
                app = app.name,
                used = unit.format(app.now),
                usual = unit.format(app.usual)
            ));
        }
        hint
    }

    fn drift_label(&self, drift: &Drift) -> String {
        let unit = self.resource.unit();
        let name = drift.app.as_deref().unwrap_or(tr!(whole_computer));
        format!(
            tr!(drift_fmt),
            name = name,
            before = unit.format(drift.before),
            now = unit.format(drift.now)
        )
    }

    fn explain(&self, chosen: &Chosen) -> String {
        let Some(used) = &chosen.used else {
            return tr!(reading_activity).to_owned();
        };
        if !used.is_recorded() {
            return tr!(not_recorded).to_owned();
        }
        let unit = self.resource.unit();
        let total = used.total.of(self.resource);
        let usual = used.usual.as_ref();
        let usual_total = usual.map(|usual| usual.total.of(self.resource));
        let average = unit.format(total);
        let mut text = match usual.map(|usual| usual.compared_with) {
            None => format!(tr!(average_fmt), used = average),
            Some(compared_with) => {
                let usual = unit.format(usual_total.unwrap_or_default());
                match compared_with {
                    ComparedWith::SameTimeOnOtherDays => {
                        format!(tr!(average_and_usual_fmt), used = average, usual = usual)
                    }
                    ComparedWith::TimeBefore => {
                        format!(tr!(average_and_before_fmt), used = average, before = usual)
                    }
                }
            }
        };
        let is_higher = usual_total.is_some_and(|usual| total > usual + usual / 10);
        let app = if is_higher {
            used.largest_growth(self.resource).map(|app| {
                format!(
                    tr!(mostly_usually_fmt),
                    app = app.name,
                    used = unit.format(app.now),
                    usual = unit.format(app.usual)
                )
            })
        } else {
            used.largest_app(self.resource)
                .map(|app| format!(tr!(mostly_fmt), app = app.name, used = unit.format(app.now)))
        };
        if let Some(app) = app {
            text.push(' ');
            text.push_str(&app);
        }
        text
    }
}

fn faint(text: &str, theme: &Theme) -> RichText {
    RichText::new(text).size(12.0).color(theme.text_dim)
}

fn range_label(range: ActivityRange) -> &'static str {
    match range {
        ActivityRange::FiveMinutes => tr!(five_minutes),
        ActivityRange::Hour => tr!(hour),
        ActivityRange::Day => tr!(day),
        ActivityRange::TwoWeeks => tr!(two_weeks),
        ActivityRange::Year => tr!(year),
    }
}

fn averaging_label(averaging: Averaging) -> &'static str {
    match averaging {
        Averaging::Off => tr!(no_average),
        Averaging::Minute => tr!(one_minute),
        Averaging::FiveMinutes => tr!(five_minutes),
    }
}

fn local(at_ms: i64) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(at_ms).single()
}

fn moment(at_ms: i64, span: Span) -> String {
    let format = if span.length() <= HOUR_MS {
        "%H:%M:%S"
    } else {
        "%a %d %b %H:%M"
    };
    local(at_ms).map_or_else(String::new, |time| time.format(format).to_string())
}

fn stretch_text(during: &Range<i64>) -> String {
    let (Some(from), Some(to)) = (local(during.start), local(during.end)) else {
        return String::new();
    };
    let is_same_day = from.date_naive() == to.date_naive();
    let end = if !is_same_day {
        "%a %d %b %H:%M"
    } else if during.end - during.start < HOUR_MS / 30 {
        "%H:%M:%S"
    } else {
        "%H:%M"
    };
    let is_today = from.date_naive() == Local::now().date_naive();
    let start = match (is_today && is_same_day, end) {
        (true, "%H:%M:%S") => "%H:%M:%S",
        (true, _) => "%H:%M",
        (false, "%H:%M:%S") => "%a %d %b %H:%M:%S",
        (false, _) => "%a %d %b %H:%M",
    };
    format!(
        tr!(time_span_fmt),
        from = from.format(start),
        to = to.format(end)
    )
}

fn unusual_label(stretch: &UnusualStretch) -> String {
    let when = stretch_text(&stretch.during);
    match &stretch.app {
        Some(app) => format!(tr!(unusual_app_fmt), app = app.name, when = when),
        None => when,
    }
}

fn paint_frame(painter: &Painter, plot: &Plot, resource: Resource, theme: &Theme) {
    let area = plot.scale.area;
    let line = Stroke::new(1.0_f32, with_alpha(theme.stroke, 0.9));
    painter.hline(area.x_range(), area.bottom(), line);
    let middle = Stroke::new(1.0_f32, with_alpha(theme.stroke, 0.5));
    painter.hline(area.x_range(), area.center().y, middle);
    let half = resource.unit().format((plot.highest / 2.0) as u64);
    painter.text(
        area.left_center() - Vec2::new(0.0, 1.0),
        Align2::LEFT_BOTTOM,
        half,
        FontId::proportional(10.5),
        theme.text_faint,
    );
}

fn paint_strip(painter: &Painter, edges: &[(Pos2, Pos2)], above: Color32, below: Color32) {
    let mut mesh = Mesh::default();
    for (high, low) in edges {
        mesh.colored_vertex(*high, above);
        mesh.colored_vertex(*low, below);
    }
    for first in (0..edges.len().saturating_sub(1) as u32).map(|index| index * 2) {
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 3, first + 2);
    }
    painter.add(Shape::mesh(mesh));
}

fn paint_raw(painter: &Painter, plot: &Plot, run: &[LinePoint], color: Color32) {
    let line = run.iter().map(|point| plot.at(point.at_ms, point.raw));
    let stroke = Stroke::new(1.0_f32, with_alpha(color, 0.28));
    painter.add(Shape::line(line.collect(), stroke));
}

fn paint_line(painter: &Painter, plot: &Plot, run: &[LinePoint], color: Color32) {
    let line = run.iter().map(|point| plot.at(point.at_ms, point.amount));
    let line: Vec<Pos2> = line.collect();
    let base = plot.scale.area.bottom();
    let edges = line.iter().map(|point| (*point, Pos2::new(point.x, base)));
    let edges: Vec<_> = edges.collect();
    let fill = with_alpha(color, 0.12);
    paint_strip(painter, &edges, fill, fill);
    painter.add(Shape::line(line, Stroke::new(1.8_f32, color)));
}

fn paint_selection(
    painter: &Painter,
    plot: &Plot,
    bar: &ActivityBar,
    pointer: Option<Pos2>,
    theme: &Theme,
) {
    let scale = &plot.scale;
    let dragged = bar.drag_from.zip(pointer);
    let dragged = dragged.map(|(from, at)| Span::between(from, scale.time(at.x)));
    let Some(span) = dragged.or(bar.chosen().map(|chosen| chosen.span)) else {
        return;
    };
    let from = scale.x(span.from);
    let to = scale.x(span.to).max(from + 2.0);
    let band = Rect::from_x_y_ranges(from..=to, scale.area.y_range());
    painter.rect_filled(band, cr(2.0), with_alpha(theme.accent, 0.28));
    let edge = Stroke::new(1.0_f32, theme.accent);
    painter.vline(from, scale.area.y_range(), edge);
    painter.vline(to, scale.area.y_range(), edge);
}

fn paint_pointer(painter: &Painter, plot: &Plot, at: Pos2, theme: &Theme) {
    let area = plot.scale.area;
    let x = at.x.clamp(area.left(), area.right());
    let line = Stroke::new(1.0_f32, with_alpha(theme.text_dim, 0.6));
    painter.vline(x, area.y_range(), line);
}

fn paint_times(painter: &Painter, scale: &Scale, bottom: f32, theme: &Theme) {
    let most = (scale.area.width() / LABEL_WIDTH).max(2.0) as i64;
    let least = scale.span.length() / most;
    let step = TIME_STEPS_MS.into_iter().find(|step| *step >= least);
    let Some(step) = step.filter(|_| scale.span.length() <= 48 * HOUR_MS) else {
        return paint_dates(painter, scale, bottom, theme);
    };
    let offset =
        local(scale.span.from).map_or(0, |time| i64::from(time.offset().local_minus_utc()) * 1_000);
    let first = (scale.span.from + offset).div_euclid(step) + 1;
    let last = (scale.span.to + offset).div_euclid(step);
    for at_ms in (first..=last).map(|index| index * step - offset) {
        let Some(time) = local(at_ms) else {
            continue;
        };
        let is_midnight = (at_ms + offset).rem_euclid(24 * HOUR_MS) == 0;
        let format = if is_midnight { "%d %b" } else { "%H:%M" };
        let x = scale.x(at_ms);
        let half = LABEL_WIDTH / 4.0;
        if x - half < scale.area.left() || x + half > scale.area.right() {
            continue;
        }
        painter.text(
            Pos2::new(x, bottom),
            Align2::CENTER_BOTTOM,
            time.format(format),
            FontId::proportional(10.5),
            theme.text_faint,
        );
    }
}

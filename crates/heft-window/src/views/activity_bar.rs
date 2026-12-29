use crate::activity_bar::{ActivityBar, ActivityRange, Averaging, Chosen, LinePoint};
use crate::time_bar::Span;
use crate::views::readings::resource_summary;
use crate::views::time_bar::{Scale, paint_dates, paint_strip};
use chrono::{DateTime, Local, TimeZone};
use egui::{
    Align, Align2, Color32, CursorIcon, FontId, Frame, Label, Layout, Painter, Pos2, Rect,
    Response, RichText, Sense, Shape, Stroke, Ui, UiBuilder, Vec2,
};
use heft_application::{ComparedWith, Drift, Patterns, UnusualStretch, UsualHour};
use heft_core::format::{format_bytes, format_pct};
use heft_core::resources::{TelemetryHistory, TelemetrySnapshot};
use heft_core::{Load, Resource};
use heft_ui::readings::resource_color;
use heft_ui::{
    PillStyle, Theme, card, cr, paint_empty_chart, paint_filled_line, pill_button, tr, with_alpha,
};
use std::ops::Range;

const PLOT_HEIGHT: f32 = 84.0;
const LABELS_HEIGHT: f32 = 18.0;
const PAST_TEXT_HEIGHT: f32 = 34.0;
const SIDE_MARGIN: f32 = 10.0;
const ONE_LINE_HEADER: f32 = 540.0;
const REACH: f32 = 10.0;
const HEADROOM: f64 = 1.15;
const LEAST_CPU: f64 = 1_000.0;
const LEAST_TRAFFIC: f64 = 100_000.0;
const MOST_UNUSUAL: usize = 3;
const HOUR_MS: i64 = 3_600_000;
const TIME: &str = "%H:%M";
const DAY_AND_TIME: &str = "%a %d %b %H:%M";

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
        ui.add_space(6.0);
        self.details(ui, bar, theme);
    }

    fn details(&self, ui: &mut Ui, bar: &mut ActivityBar, theme: &Theme) {
        let live = |ui: &mut Ui| resource_summary(ui, self.resource, self.live, theme);
        let Some(chosen) = bar.chosen() else {
            return live(ui);
        };
        let when = stretch_text(&(chosen.span.from..chosen.span.to));
        let used = self.explain(chosen);
        let right = ui.max_rect().right();
        let hidden = UiBuilder::new().invisible();
        let mut place = ui.scope_builder(hidden, live).response.rect;
        place.max.x = right;
        ui.scope_builder(UiBuilder::new().max_rect(place), |ui| {
            Frame::new()
                .fill(with_alpha(theme.accent, 0.12))
                .stroke(Stroke::new(1.0_f32, theme.stroke))
                .corner_radius(cr(10.0))
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    self.past(ui, bar, &when, &used, theme);
                });
        });
    }

    fn past(&self, ui: &mut Ui, bar: &mut ActivityBar, when: &str, used: &str, theme: &Theme) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let id = ui.scope_id().with("activity_bar_now");
            if pill_button(ui, id, tr!(back_to_now), false, PillStyle::Subtle, theme).clicked() {
                bar.choose(None);
            }
            let size = Vec2::new(ui.available_width(), PAST_TEXT_HEIGHT);
            ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    let when = RichText::new(when).size(12.5).strong();
                    ui.label(when.color(theme.text));
                    ui.add(Label::new(faint(tr!(live_only), theme)).truncate());
                });
                let used = RichText::new(used).size(12.0).color(theme.text);
                ui.add(Label::new(used).truncate());
            });
        });
    }

    fn header(&self, ui: &mut Ui, bar: &mut ActivityBar, averaging: &mut Averaging, theme: &Theme) {
        let is_one_line = ui.available_width() >= ONE_LINE_HEADER;
        if !is_one_line {
            ui.horizontal(|ui| self.reading(ui, bar, theme));
        }
        ui.horizontal(|ui| {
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
                if is_one_line {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        self.reading(ui, bar, theme);
                    });
                }
            });
        });
    }

    fn reading(&self, ui: &mut Ui, bar: &ActivityBar, theme: &Theme) {
        ui.spacing_mut().item_spacing.x = 8.0;
        let title = RichText::new(self.resource.label()).size(13.0).strong();
        ui.label(title.color(theme.text));
        if bar.chosen().is_some() {
            return;
        }
        let layout = |text| {
            let font = FontId::proportional(12.0);
            ui.painter().layout_no_wrap(text, font, theme.text_dim)
        };
        let mut shown = layout(self.use_now());
        if shown.size().x > ui.available_width() {
            shown = layout(self.least_now());
        }
        let hint = format!("{}\n{}", self.use_now(), self.machine());
        ui.label(shown).on_hover_text(hint);
    }

    fn least_now(&self) -> String {
        match self.resource {
            Resource::Cpu => format_pct(self.now.cpu.total_pct),
            Resource::Memory | Resource::Disk => format_pct(self.now.memory.used_pct()),
            Resource::Network => {
                let traffic = self.now.network.unwrap_or_default();
                self.resource.unit().format(traffic.per_sec())
            }
        }
    }

    fn use_now(&self) -> String {
        let now = self.now;
        match self.resource {
            Resource::Cpu => format!(tr!(cpu_now_fmt), used = format_pct(now.cpu.total_pct)),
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
        let color = resource_color(self.resource, theme);
        for run in &line {
            if averaging != Averaging::Off && bar.range <= ActivityRange::Day {
                paint_raw(&painter, &plot, run, color);
            }
            paint_line(&painter, &plot, run, color);
        }
        if line.is_empty() {
            paint_empty_chart(&painter, area, tr!(no_activity_yet), theme);
        }
        paint_dates(&painter, &plot.scale, rect.bottom(), theme);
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
            paint_strip(painter, &edges.collect::<Vec<_>>(), fill);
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
        DAY_AND_TIME
    };
    local(at_ms).map_or_else(String::new, |time| time.format(format).to_string())
}

fn stretch_text(during: &Range<i64>) -> String {
    let (Some(from), Some(to)) = (local(during.start), local(during.end)) else {
        return String::new();
    };
    let is_same_day = from.date_naive() == to.date_naive();
    let is_today = to.date_naive() == Local::now().date_naive();
    let end = if is_same_day { TIME } else { DAY_AND_TIME };
    let start = if is_today { end } else { DAY_AND_TIME };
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

fn paint_raw(painter: &Painter, plot: &Plot, run: &[LinePoint], color: Color32) {
    let line = run.iter().map(|point| plot.at(point.at_ms, point.raw));
    let stroke = Stroke::new(1.0_f32, with_alpha(color, 0.28));
    painter.add(Shape::line(line.collect(), stroke));
}

fn paint_line(painter: &Painter, plot: &Plot, run: &[LinePoint], color: Color32) {
    let line = run.iter().map(|point| plot.at(point.at_ms, point.amount));
    let base = plot.scale.area.bottom();
    let stroke = Stroke::new(1.8_f32, color);
    paint_filled_line(painter, line.collect(), base, stroke, [0.12; 2]);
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

use crate::time_bar::{ShownTime, Span, TimeBar, TimeRange};
use crate::views::browse::date_text;
use chrono::{DateTime, Datelike, Days, Local, NaiveTime, TimeZone};
use egui::{
    Align, Align2, Color32, CursorIcon, FontId, Key, Label, Layout, Mesh, Painter, Pos2, Rect,
    Response, RichText, Sense, Shape, Stroke, Ui, Vec2,
};
use heft_application::Comparison;
use heft_core::format::{collapse_home, format_bytes};
use heft_core::snapshot::SnapshotMeta;
use heft_ui::{PillStyle, Theme, card, cr, pill_button, tr, with_alpha};

const ONE_ROW_HEADER: f32 = 630.0;
const HEADER_HEIGHT: f32 = 26.0;
const PLOT_HEIGHT: f32 = 58.0;
const LABELS_HEIGHT: f32 = 18.0;
const SIDE_MARGIN: f32 = 10.0;
const DOT_RADIUS: f32 = 5.5;
const GROUP_RADIUS: f32 = 8.5;
const DOTS_MERGE_WITHIN: f32 = 15.0;
const REACH: f32 = 12.0;
const LABEL_WIDTH: f32 = 84.0;
const WORTH_MENTIONING: u64 = 100;
const LEAST_SPREAD: u64 = 1 << 30;
const MINUTE_MS: i64 = 60_000;
const DAY: i64 = 24 * 60;
const TIME_STEPS: [i64; 11] = [1, 2, 5, 10, 15, 30, 60, 120, 180, 360, 720];
const LONGEST_GAP_MS: i64 = 3 * 3_600_000;
const LONGEST_DAILY_GAP_MS: i64 = 48 * 3_600_000;

pub enum TimeBarAction {
    Show(ShownTime),
    Scan,
    Save,
    Rename { id: String, label: String },
    TogglePin(String),
    Delete(String),
}

pub struct TimeBarView<'a> {
    pub scans: Vec<&'a SnapshotMeta>,
    pub home: &'a str,
    pub free_now: Option<u64>,
    pub has_live_scan: bool,
    pub is_scanning: bool,
    pub is_loading: bool,
    pub comparison: Option<&'a Comparison>,
    pub now_ms: i64,
}

struct Status {
    title: String,
    details: String,
    button: Option<&'static str>,
}

struct Dot<'a> {
    x: f32,
    scans: Vec<&'a SnapshotMeta>,
}

pub(super) struct Scale {
    pub span: Span,
    pub area: Rect,
}

impl Scale {
    pub fn x(&self, at_ms: i64) -> f32 {
        let share = (at_ms - self.span.from) as f64 / self.span.length() as f64;
        self.area.left() + self.area.width() * share as f32
    }

    pub fn time(&self, x: f32) -> i64 {
        let share = f64::from((x - self.area.left()) / self.area.width().max(1.0));
        let share = share.clamp(0.0, 1.0);
        self.span.from + (self.span.length() as f64 * share) as i64
    }
}

fn header_row(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(HEADER_HEIGHT);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            contents(ui);
        });
    });
}

impl<'a> TimeBarView<'a> {
    pub fn show(self, ui: &mut Ui, bar: &mut TimeBar, theme: &Theme) -> Option<TimeBarAction> {
        let mut action = None;
        bar.has_plot |= !self.scans.is_empty() || bar.free.len() > 1;
        card(ui, theme, |ui| {
            action = ui.vertical(|ui| self.header(ui, bar, theme)).inner;
            if bar.has_plot {
                ui.add_space(2.0);
                action = self.plot(ui, bar, theme).or(action.take());
            }
        });
        action
    }

    fn header(&self, ui: &mut Ui, bar: &mut TimeBar, theme: &Theme) -> Option<TimeBarAction> {
        let mut action = None;
        let is_one_row = ui.available_width() >= ONE_ROW_HEADER;
        let mut chosen = None;
        header_row(ui, |ui| {
            action = self.capture_button(ui, theme);
            if bar.has_plot && is_one_row {
                chosen = self.plot_buttons(ui, bar, theme);
            }
            action = self.render_status(ui, bar, theme).or(action.take());
        });
        if bar.has_plot && !is_one_row {
            header_row(ui, |ui| chosen = self.plot_buttons(ui, bar, theme));
        }
        chosen.map(TimeBarAction::Show).or(action)
    }

    fn plot_buttons(&self, ui: &mut Ui, bar: &mut TimeBar, theme: &Theme) -> Option<ShownTime> {
        let chosen = self.compare_menu(ui, bar.shown());
        for range in TimeRange::ALL.into_iter().rev() {
            let id = ui.scope_id().with(range);
            let is_active = bar.zoom.is_none() && bar.range == range;
            let label = range_label(range);
            if pill_button(ui, id, label, is_active, PillStyle::Ghost, theme).clicked() {
                bar.range = range;
                bar.zoom = None;
            }
        }
        chosen
    }

    fn render_status(
        &self,
        ui: &mut Ui,
        bar: &mut TimeBar,
        theme: &Theme,
    ) -> Option<TimeBarAction> {
        let status = self.status(bar);
        let mut action = None;
        let id = ui.scope_id().with("time_bar_status");
        if let Some(label) = status.button
            && pill_button(ui, id, label, false, PillStyle::Subtle, theme).clicked()
            && bar.unexplained.take().is_none()
        {
            if *bar.shown() == ShownTime::Now {
                bar.ignore_move(self.free_now);
            } else {
                action = Some(TimeBarAction::Show(ShownTime::Now));
            }
        }
        ui.add_space(8.0);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let title = RichText::new(status.title).size(13.0).strong();
            ui.add(Label::new(title.color(theme.text)).truncate());
            let details = RichText::new(status.details).size(12.0);
            ui.add(Label::new(details.color(theme.text_dim)).truncate());
        });
        action
    }

    fn capture_button(&self, ui: &mut Ui, theme: &Theme) -> Option<TimeBarAction> {
        if self.is_scanning {
            ui.label(RichText::new(tr!(scanning_now)).color(theme.text_dim));
            return None;
        }
        let id = ui.scope_id().with("time_bar_capture");
        let (label, action) = if self.has_live_scan {
            (tr!(save_snapshot), TimeBarAction::Save)
        } else {
            (tr!(scan_and_save), TimeBarAction::Scan)
        };
        pill_button(ui, id, label, false, PillStyle::Primary, theme)
            .clicked()
            .then_some(action)
    }

    fn compare_menu(&self, ui: &mut Ui, shown: &ShownTime) -> Option<ShownTime> {
        let viewed = match shown {
            ShownTime::Scan(id) => self.scan(id),
            _ if self.has_live_scan => None,
            _ => self.scans.last().copied(),
        };
        let is_viewed = |scan: &SnapshotMeta| viewed.is_some_and(|viewed| viewed.id == scan.id);
        let others: Vec<_> = self.scans.iter().filter(|scan| !is_viewed(scan)).collect();
        let offers_now = viewed.is_some() && self.has_live_scan;
        let mut chosen = None;
        ui.add_enabled_ui(offers_now || !others.is_empty(), |ui| {
            ui.menu_button(tr!(compare_with), |ui| {
                if let Some(viewed) = viewed.filter(|_| offers_now)
                    && ui.button(tr!(now)).clicked()
                {
                    chosen = Some(ShownTime::change(viewed, None));
                }
                for scan in others.iter().rev() {
                    if ui.button(self.name_of(scan)).clicked() {
                        chosen = Some(ShownTime::change(scan, viewed));
                    }
                }
            });
        });
        chosen
    }

    fn scan(&self, id: &str) -> Option<&'a SnapshotMeta> {
        self.scans.iter().find(|scan| scan.id == id).copied()
    }

    fn plot(&self, ui: &mut Ui, bar: &mut TimeBar, theme: &Theme) -> Option<TimeBarAction> {
        let size = Vec2::new(ui.available_width(), PLOT_HEIGHT + LABELS_HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let area = Rect::from_min_max(
            rect.min + Vec2::new(SIDE_MARGIN, 0.0),
            Pos2::new(rect.right() - SIDE_MARGIN, rect.top() + PLOT_HEIGHT - 9.0),
        );
        let span = bar.visible(self.now_ms);
        let scale = Scale { span, area };
        let painter = ui.painter_at(rect);
        let dots = self.dots(&scale);
        let pointer = response.hover_pos();
        let touched = pointer.and_then(|at| nearest_dot(&dots, at.x));

        self.paint_selection(&painter, bar, &scale, pointer, theme);
        paint_free_space(&painter, bar, &scale, theme);
        paint_dates(&painter, &scale, rect.bottom(), theme);
        self.paint_dots(&painter, bar.shown(), &scale, &dots, touched, theme);

        if touched.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let action = self.follow_pointer(&response, bar, &scale, touched);
        let action = self.scan_menu(&response, bar, touched).or(action);
        if bar.drag_from.is_none()
            && let Some(at) = pointer
        {
            let hint = match touched {
                Some(dot) => self.dot_hint(dot),
                None => free_hint(bar, scale.time(at.x)),
            };
            if !hint.is_empty() {
                response.on_hover_text_at_pointer(hint);
            }
        }
        action
    }

    fn dots(&self, scale: &Scale) -> Vec<Dot<'a>> {
        let mut dots: Vec<Dot<'a>> = Vec::new();
        for scan in &self.scans {
            if !scale.span.contains(scan.created_at_ms) {
                continue;
            }
            let x = scale.x(scan.created_at_ms);
            match dots.last_mut() {
                Some(dot) if x - scale.x(last_time(dot)) < DOTS_MERGE_WITHIN => {
                    dot.scans.push(scan);
                    let first = scale.x(dot.scans[0].created_at_ms);
                    dot.x = (first + x) / 2.0;
                }
                _ => dots.push(Dot {
                    x,
                    scans: vec![scan],
                }),
            }
        }
        dots
    }

    fn follow_pointer(
        &self,
        response: &Response,
        bar: &mut TimeBar,
        scale: &Scale,
        touched: Option<&Dot<'a>>,
    ) -> Option<TimeBarAction> {
        if response.drag_started_by(egui::PointerButton::Primary) {
            let pressed = response.ctx.input(|i| i.pointer.press_origin());
            bar.drag_from = pressed.map(|at| scale.time(at.x));
        }
        if response.drag_stopped() {
            let from = bar.drag_from.take()?;
            let to = scale.time(response.interact_pointer_pos()?.x);
            return self.chosen_by_drag(bar, scale, from, to);
        }
        if !response.clicked() {
            return None;
        }
        let at = response.interact_pointer_pos()?;
        match touched {
            Some(dot) if dot.scans.len() > 1 => {
                bar.zoom = Span::around(&dot.scans);
                None
            }
            Some(dot) => Some(TimeBarAction::Show(ShownTime::Scan(
                dot.scans[0].id.clone(),
            ))),
            None if self.is_now(scale, at.x) => Some(TimeBarAction::Show(ShownTime::Now)),
            None => None,
        }
    }

    fn chosen_by_drag(
        &self,
        bar: &mut TimeBar,
        scale: &Scale,
        from: i64,
        to: i64,
    ) -> Option<TimeBarAction> {
        let dragged = Span::between(from, to);
        let ends_now = self.is_now(scale, scale.x(dragged.to));
        let before = self.scan_near(scale, dragged.from);
        let after = self.scan_near(scale, dragged.to);
        let shown = match (before, after) {
            (Some(before), _) if ends_now && self.has_live_scan => {
                Some(ShownTime::change(before, None))
            }
            (Some(before), Some(after)) if before.id != after.id => {
                Some(ShownTime::change(before, Some(after)))
            }
            _ => None,
        };
        if shown.is_none() {
            bar.unexplained = Some(dragged);
        }
        shown.map(TimeBarAction::Show)
    }

    fn scan_near(&self, scale: &Scale, at_ms: i64) -> Option<&'a SnapshotMeta> {
        let distance = |scan: &SnapshotMeta| (scale.x(scan.created_at_ms) - scale.x(at_ms)).abs();
        let scans = self.scans.iter().copied();
        let nearest = scans.min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
        (distance(nearest) <= REACH).then_some(nearest)
    }

    fn is_now(&self, scale: &Scale, x: f32) -> bool {
        scale.span.contains(self.now_ms) && (scale.x(self.now_ms) - x).abs() <= REACH
    }

    fn scan_menu(
        &self,
        response: &Response,
        bar: &mut TimeBar,
        touched: Option<&Dot<'a>>,
    ) -> Option<TimeBarAction> {
        if response.secondary_clicked() {
            let scan = touched.and_then(|dot| dot.scans.last());
            bar.menu_scan = scan.map(|scan| scan.id.clone());
            bar.new_label = scan.map(|scan| scan.label.clone()).unwrap_or_default();
        }
        let scan = self.scan(bar.menu_scan.as_deref()?)?;
        let mut action = None;
        let menu = egui::Popup::context_menu(response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        menu.show(|ui| {
            ui.label(RichText::new(self.name_of(scan)).strong());
            let label = ui.text_edit_singleline(&mut bar.new_label);
            let is_entered = label.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if ui.button(tr!(rename)).clicked() || is_entered {
                action = Some(TimeBarAction::Rename {
                    id: scan.id.clone(),
                    label: bar.new_label.trim().to_owned(),
                });
            }
            let pin = if scan.pinned {
                tr!(unpin_snapshot)
            } else {
                tr!(pin_snapshot)
            };
            if ui.button(pin).clicked() {
                action = Some(TimeBarAction::TogglePin(scan.id.clone()));
            }
            let delete = egui::Button::new(tr!(delete_snapshot));
            if ui.add_enabled(!scan.pinned, delete).clicked() {
                action = Some(TimeBarAction::Delete(scan.id.clone()));
            }
        });
        if action.is_some() {
            egui::Popup::close_all(&response.ctx);
        }
        action
    }

    fn status(&self, bar: &TimeBar) -> Status {
        if let Some(span) = bar.unexplained {
            return self.unexplained(bar, span);
        }
        match bar.shown() {
            ShownTime::Now => self.suggestion(bar).unwrap_or_else(|| Status {
                title: tr!(free_space).to_owned(),
                details: self.free_now_text(),
                button: None,
            }),
            ShownTime::Scan(id) => Status {
                title: self.time_of(id),
                details: self
                    .scan(id)
                    .map_or_else(String::new, |scan| self.contents_of(scan)),
                button: Some(tr!(back_to_now)),
            },
            ShownTime::Change { before, .. } => {
                let after = bar.shown().shown_scan();
                let after = after.map_or_else(|| tr!(now).to_owned(), |id| self.time_of(id));
                let before = self.time_of(before);
                let span = format!(tr!(time_span_fmt), from = before, to = after);
                let (title, more) = self.change_summary();
                Status {
                    title,
                    details: format!("{span}{more}"),
                    button: Some(tr!(back_to_now)),
                }
            }
        }
    }

    fn free_now_text(&self) -> String {
        self.free_now.map_or_else(String::new, |free| {
            format!(tr!(free_now_fmt), bytes = format_bytes(free))
        })
    }

    fn change_summary(&self) -> (String, String) {
        let only = |text: &str| (text.to_owned(), String::new());
        if self.is_loading {
            return only(tr!(opening_scans));
        }
        let Some(comparison) = self.comparison else {
            return only(tr!(folder_in_one_scan));
        };
        let moved = comparison.grew + comparison.shrank;
        let bytes = format_bytes(comparison.in_one_scan);
        let in_one_scan = format!(tr!(in_one_scan_fmt), bytes = bytes);
        let is_worth_it = comparison.in_one_scan > moved / WORTH_MENTIONING;
        if moved == 0 {
            return only(if is_worth_it {
                &in_one_scan
            } else {
                tr!(nothing_changed)
            });
        }
        let summary = format!(
            tr!(change_summary_fmt),
            grew = format_bytes(comparison.grew),
            shrank = format_bytes(comparison.shrank)
        );
        let more = format!("  ·  {in_one_scan}");
        (summary, if is_worth_it { more } else { String::new() })
    }

    fn contents_of(&self, scan: &SnapshotMeta) -> String {
        let path = match collapse_home(&scan.root_path, self.home) {
            path if path == "~" => tr!(home_folder).to_owned(),
            path => path,
        };
        let bytes = format_bytes(scan.total_bytes);
        format!(tr!(scan_contents_fmt), path = path, bytes = bytes)
    }

    fn name_of(&self, scan: &SnapshotMeta) -> String {
        let contents = self.contents_of(scan);
        format!(tr!(scan_name_fmt), when = when(scan), contents = contents)
    }

    fn dot_hint(&self, dot: &Dot<'_>) -> String {
        match dot.scans.as_slice() {
            [scan] => format!("{}\n{}", self.name_of(scan), scan.label),
            scans => format!(tr!(scans_to_zoom_fmt), count = scans.len()),
        }
    }

    fn time_of(&self, id: &str) -> String {
        self.scan(id).map_or_else(String::new, when)
    }

    fn unexplained(&self, bar: &TimeBar, span: Span) -> Status {
        let moved = bar.free_at(span.from).zip(bar.free_at(span.to));
        let title = moved.map_or_else(
            || tr!(free_space_unknown).to_owned(),
            |(before, after)| free_change(after.cast_signed() - before.cast_signed()),
        );
        let span = format!(
            tr!(time_span_fmt),
            from = date_text(span.from / 1000),
            to = date_text(span.to / 1000)
        );
        Status {
            title,
            details: format!("{span}  ·  {}", tr!(no_scans_there)),
            button: Some(tr!(close)),
        }
    }

    fn suggestion(&self, bar: &TimeBar) -> Option<Status> {
        let saved = self.scans.last().map(|scan| scan.created_at_ms);
        let scanned_at = saved.max(bar.scanned_at).filter(|_| !self.is_scanning)?;
        let moved = bar.moved_enough_to_scan(scanned_at, self.free_now?)?;
        let since = format!(
            tr!(since_last_scan_fmt),
            when = date_text(scanned_at / 1000)
        );
        Some(Status {
            title: free_change(moved),
            details: format!("{}  ·  {since}", self.free_now_text()),
            button: Some(tr!(not_now)),
        })
    }

    fn paint_selection(
        &self,
        painter: &Painter,
        bar: &TimeBar,
        scale: &Scale,
        pointer: Option<Pos2>,
        theme: &Theme,
    ) {
        let dragged = bar.drag_from.zip(pointer);
        let dragged = dragged.map(|(from, at)| Span::between(from, scale.time(at.x)));
        let compared = bar.shown().earlier_scan().and_then(|id| self.scan(id));
        let compared = compared.map(|before| {
            let after = bar.shown().shown_scan().and_then(|id| self.scan(id));
            let after = after.map_or(self.now_ms, |scan| scan.created_at_ms);
            Span::between(before.created_at_ms, after)
        });
        let Some(span) = dragged.or(bar.unexplained).or(compared) else {
            return;
        };
        let band =
            Rect::from_x_y_ranges(scale.x(span.from)..=scale.x(span.to), scale.area.y_range());
        painter.rect_filled(band, cr(2.0), with_alpha(theme.accent, 0.22));
    }

    fn paint_dots(
        &self,
        painter: &Painter,
        shown: &ShownTime,
        scale: &Scale,
        dots: &[Dot<'_>],
        touched: Option<&Dot<'_>>,
        theme: &Theme,
    ) {
        let base = scale.area.bottom();
        for dot in dots {
            let center = Pos2::new(dot.x, base);
            let is_shown = dot.scans.iter().any(|scan| shown.uses(&scan.id));
            let is_touched = touched.is_some_and(|touched| touched.x == dot.x);
            let is_group = dot.scans.len() > 1;
            let radius = if is_group { GROUP_RADIUS } else { DOT_RADIUS };
            let radius = radius + if is_touched { 1.5 } else { 0.0 };
            let fill = if is_shown {
                theme.accent
            } else {
                theme.surface
            };
            let edge = if is_shown { theme.accent } else { theme.text };
            painter.circle(center, radius, fill, Stroke::new(1.8_f32, edge));
            if is_group {
                painter.text(
                    center,
                    Align2::CENTER_CENTER,
                    dot.scans.len(),
                    FontId::proportional(10.5),
                    theme.text,
                );
            }
        }
        if scale.span.contains(self.now_ms) {
            let x = scale.x(self.now_ms);
            let color = if shown.shown_scan().is_none() {
                theme.accent
            } else {
                theme.text_faint
            };
            painter.vline(x, scale.area.y_range(), Stroke::new(2.0_f32, color));
        }
    }
}

fn range_label(range: TimeRange) -> &'static str {
    match range {
        TimeRange::TwoWeeks => tr!(two_weeks),
        TimeRange::Month => tr!(month),
        TimeRange::Year => tr!(year),
    }
}

fn last_time(dot: &Dot<'_>) -> i64 {
    dot.scans.last().map_or(0, |scan| scan.created_at_ms)
}

fn nearest_dot<'d, 'a>(dots: &'d [Dot<'a>], x: f32) -> Option<&'d Dot<'a>> {
    let distance = |dot: &Dot<'_>| (dot.x - x).abs();
    let nearest = dots
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
    (distance(nearest) <= REACH).then_some(nearest)
}

fn when(scan: &SnapshotMeta) -> String {
    date_text(scan.created_at_ms / 1000)
}

fn free_hint(bar: &TimeBar, at_ms: i64) -> String {
    let when = date_text(at_ms / 1000);
    bar.free_at(at_ms).map_or_else(String::new, |free| {
        let bytes = format_bytes(free);
        format!(tr!(free_then_fmt), when = when, bytes = bytes)
    })
}

fn free_change(moved: i64) -> String {
    let bytes = format_bytes(moved.unsigned_abs());
    if moved < 0 {
        format!(tr!(free_space_fell_fmt), bytes = bytes)
    } else {
        format!(tr!(free_space_rose_fmt), bytes = bytes)
    }
}

pub(super) fn note<R>(
    ui: &mut Ui,
    title: &str,
    details: &str,
    theme: &Theme,
    buttons: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(with_alpha(theme.accent, 0.12))
        .corner_radius(cr(6.0))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let pressed = buttons(ui);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let title = RichText::new(title).size(12.5).strong();
                        ui.label(title.color(theme.text));
                        let details = RichText::new(details).size(12.0).color(theme.text_dim);
                        ui.add(egui::Label::new(details).truncate())
                    });
                    pressed
                })
                .inner
            })
            .inner
        })
        .inner
}

fn paint_free_space(painter: &Painter, bar: &TimeBar, scale: &Scale, theme: &Theme) {
    let area = scale.area;
    let base = Stroke::new(1.0_f32, with_alpha(theme.stroke, 0.9));
    painter.hline(area.x_range(), area.bottom(), base);
    let shown = bar.free.iter().filter(|p| scale.span.contains(p.at_ms));
    let shown: Vec<_> = shown.copied().collect();
    let sizes = || shown.iter().map(|point| point.bytes);
    let (Some(least), Some(most)) = (sizes().min(), sizes().max()) else {
        return;
    };
    let least = least.saturating_sub((most - least).max(LEAST_SPREAD) / 4);
    let spread = (most - least).max(LEAST_SPREAD) as f32;
    let place = |point: &heft_application::FreeSpace| {
        let up = (point.bytes - least) as f32 / spread;
        let y = area.bottom() - (area.height() - 6.0) * up;
        Pos2::new(scale.x(point.at_ms), y)
    };
    let longest_gap = if scale.span.length() > TimeRange::Month.until(0).length() {
        LONGEST_DAILY_GAP_MS
    } else {
        LONGEST_GAP_MS
    };
    for run in shown.chunk_by(|a, b| b.at_ms - a.at_ms <= longest_gap) {
        let line: Vec<Pos2> = run.iter().map(place).collect();
        let fill = with_alpha(theme.accent, 0.13);
        let edges = line
            .iter()
            .map(|point| (*point, Pos2::new(point.x, area.bottom())));
        paint_strip(painter, &edges.collect::<Vec<_>>(), fill);
        painter.add(Shape::line(line, Stroke::new(1.6_f32, theme.accent)));
    }
}

pub(super) fn paint_strip(painter: &Painter, edges: &[(Pos2, Pos2)], fill: Color32) {
    let mut mesh = Mesh::default();
    for (high, low) in edges {
        mesh.colored_vertex(*high, fill);
        mesh.colored_vertex(*low, fill);
    }
    for first in (0..edges.len().saturating_sub(1) as u32).map(|index| index * 2) {
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 3, first + 2);
    }
    painter.add(Shape::mesh(mesh));
}

pub(super) fn paint_dates(painter: &Painter, scale: &Scale, bottom: f32, theme: &Theme) {
    let most = (scale.area.width() / LABEL_WIDTH).max(2.0) as usize;
    let mut last_right = f32::NEG_INFINITY;
    for (at_ms, label) in dates(scale.span, most) {
        let x = scale.x(at_ms);
        let align = if x + LABEL_WIDTH / 2.0 > scale.area.right() {
            Align2::RIGHT_BOTTOM
        } else if x - LABEL_WIDTH / 2.0 < scale.area.left() {
            Align2::LEFT_BOTTOM
        } else {
            Align2::CENTER_BOTTOM
        };
        let font = FontId::proportional(10.5);
        let galley = painter.layout_no_wrap(label, font, theme.text_faint);
        let place = align.anchor_size(Pos2::new(x, bottom), galley.size());
        if place.left() > last_right + 8.0 {
            last_right = place.right();
            painter.galley(place.min, galley, theme.text_faint);
        }
    }
}

fn dates(span: Span, most: usize) -> Vec<(i64, String)> {
    let local = |at_ms: i64| Local.timestamp_millis_opt(at_ms).single();
    let (Some(from), Some(to)) = (local(span.from), local(span.to)) else {
        return Vec::new();
    };
    let days = (to.date_naive() - from.date_naive()).num_days();
    if days <= 2 {
        let least = span.length() / most as i64;
        let step = TIME_STEPS
            .into_iter()
            .find(|minutes| minutes * MINUTE_MS >= least);
        let step = step.unwrap_or(DAY) * MINUTE_MS;
        let offset = i64::from(from.offset().local_minus_utc()) * 1_000;
        let first = (span.from + offset).div_euclid(step) + 1;
        let last = (span.to + offset).div_euclid(step);
        let times = (first..=last).filter_map(|index| local(index * step - offset));
        return times
            .map(|time| {
                let format = if time.time() == NaiveTime::MIN {
                    "%d %b"
                } else {
                    "%H:%M"
                };
                (time.timestamp_millis(), time.format(format).to_string())
            })
            .collect();
    }
    let midnight = |ahead: u64| -> Option<DateTime<Local>> {
        let day = from.date_naive().checked_add_days(Days::new(ahead))?;
        day.and_time(NaiveTime::MIN)
            .and_local_timezone(Local)
            .earliest()
    };
    let days = days.unsigned_abs();
    if days > 100 {
        let firsts = (1..=days).filter_map(midnight).filter(|day| day.day() == 1);
        return firsts
            .map(|day| (day.timestamp_millis(), day.format("%b").to_string()))
            .collect();
    }
    let step = days.div_ceil(most as u64).max(1);
    let shown = (1..=days).step_by(step as usize).filter_map(midnight);
    shown
        .map(|day| (day.timestamp_millis(), day.format("%d %b").to_string()))
        .collect()
}

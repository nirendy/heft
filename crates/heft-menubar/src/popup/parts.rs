use crate::feed::{MachineReadings, MeterPoint};
use egui::{
    Align, Align2, Color32, FontId, Label, Layout, Pos2, Rect, Response, RichText, Role, Sense,
    Stroke, Ui, Vec2, WidgetInfo,
};
use heft_core::format::format_bytes;
use heft_ui::readings::Fact;
use heft_ui::{IconKind, Segment, Theme, cr, paint_icon, paint_segmented_ring, semibold, tr};

const RING: f32 = 100.0;
const METRIC_HEIGHT: f32 = 29.0;
const SECTION_HEIGHT: f32 = 22.0;

pub(super) enum Marker {
    Icon(IconKind, Color32),
    Swatch(Color32),
}

pub(super) struct Metric {
    pub marker: Marker,
    pub value: String,
    pub caption: &'static str,
}

fn describe(ui: &Ui, rect: Rect, key: &str, text: &str) {
    let id = ui.scope_id().with(key);
    let response = ui.interact(rect, id, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
}

fn swatch(ui: &Ui, center: Pos2, color: Color32) {
    let square = Rect::from_center_size(center, Vec2::splat(9.0));
    ui.painter().rect_filled(square, cr(2.5), color);
}

pub(super) fn overview(
    ui: &mut Ui,
    name: &str,
    used_pct: f32,
    segments: &[Segment],
    metrics: &[Metric],
    theme: &Theme,
) {
    let metrics_height = METRIC_HEIGHT * metrics.len() as f32;
    let size = Vec2::new(ui.available_width(), RING.max(metrics_height) + 4.0);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let ring_x = if metrics.is_empty() {
        area.center().x
    } else {
        area.left() + 16.0 + RING / 2.0
    };
    let center = Pos2::new(ring_x, area.center().y);
    let ring = Rect::from_center_size(center, Vec2::splat(RING));
    paint_segmented_ring(ui.painter(), ring, 10.0, segments, theme);
    let text = format!(tr!(meter_pct_fmt), used_pct);
    let font = FontId::new(20.0, semibold());
    ui.painter()
        .text(center, Align2::CENTER_CENTER, text, font, theme.text);
    let spoken = format!(tr!(popup_metric_fmt), name, percent(used_pct));
    describe(ui, ring, "popup_ring", &spoken);

    let left = ring.right() + 22.0;
    let top = area.center().y - metrics_height / 2.0;
    for (index, metric) in metrics.iter().enumerate() {
        let corner = Pos2::new(left, top + METRIC_HEIGHT * index as f32);
        let row = Rect::from_min_max(corner, Pos2::new(area.right(), corner.y + METRIC_HEIGHT));
        let mark = Pos2::new(row.left() + 7.0, row.center().y);
        match metric.marker {
            Marker::Icon(kind, color) => {
                let icon = Rect::from_center_size(mark, Vec2::splat(15.0));
                paint_icon(ui.painter(), icon, kind, color, 1.3);
            }
            Marker::Swatch(color) => swatch(ui, mark, color),
        }
        let text_left = row.left() + 22.0;
        ui.painter().text(
            Pos2::new(text_left, row.top()),
            Align2::LEFT_TOP,
            &metric.value,
            FontId::new(13.0, semibold()),
            theme.text,
        );
        ui.painter().text(
            Pos2::new(text_left, row.bottom() - 1.0),
            Align2::LEFT_BOTTOM,
            metric.caption,
            FontId::proportional(10.5),
            theme.text_dim,
        );
        let spoken = format!(tr!(popup_metric_fmt), metric.caption, metric.value);
        describe(ui, row, metric.caption, &spoken);
    }
}

pub(super) fn section(ui: &mut Ui, title: &str, theme: &Theme) {
    let size = Vec2::new(ui.available_width(), SECTION_HEIGHT);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let font = FontId::new(12.0, semibold());
    let start = area.left_center();
    let text = ui
        .painter()
        .text(start, Align2::LEFT_CENTER, title, font, theme.text);
    let line = Stroke::new(1.0_f32, theme.stroke);
    let rest = text.right() + 8.0..=area.right();
    ui.painter().hline(rest, start.y, line);
    describe(ui, text, title, title);
}

fn row(
    ui: &mut Ui,
    color: Option<Color32>,
    label: &str,
    value: RichText,
    theme: &Theme,
) -> Response {
    let shown = ui.horizontal(|ui| {
        if let Some(color) = color {
            let (mark, _) = ui.allocate_exact_size(Vec2::new(10.0, 16.0), Sense::hover());
            swatch(ui, mark.center(), color);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let font = FontId::new(12.0, semibold());
            ui.add(Label::new(value.font(font)).truncate());
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let label = RichText::new(label).size(12.0).color(theme.text);
                ui.add(Label::new(label).truncate());
            });
        });
    });
    shown.response
}

pub(super) fn detail(ui: &mut Ui, color: Option<Color32>, label: &str, value: &str, theme: &Theme) {
    row(
        ui,
        color,
        label,
        RichText::new(value).color(theme.text),
        theme,
    );
}

pub(super) fn facts(ui: &mut Ui, facts: &[Fact], theme: &Theme) {
    for fact in facts {
        let color = if fact.alert { theme.warn } else { theme.text };
        let value = RichText::new(&fact.value).color(color);
        let shown = row(ui, None, &fact.label, value, theme);
        if let Some(hint) = fact.hint {
            shown.on_hover_text(hint);
        }
    }
}

pub(super) fn precise_bytes(bytes: u64) -> String {
    const GIB: u64 = 1 << 30;
    if (GIB..100 * GIB).contains(&bytes) {
        format!(tr!(popup_gib_fmt), bytes as f64 / GIB as f64)
    } else {
        format_bytes(bytes)
    }
}

pub(super) fn percent(value: f32) -> String {
    format!(tr!(meter_pct_fmt), value)
}

pub(super) fn chart_area(ui: &mut Ui, height: f32) -> Rect {
    let size = Vec2::new(ui.available_width(), height);
    ui.allocate_exact_size(size, Sense::hover()).0
}

pub(super) fn history_title(readings: &MachineReadings) -> String {
    let at = |point: Option<&MeterPoint>| point.map_or(0, |point| point.at_ms);
    let points = &readings.points;
    let seconds = (at(points.back()) - at(points.front())).max(0) / 1000;
    if seconds < 60 {
        format!(tr!(popup_last_seconds_fmt), seconds)
    } else {
        format!(tr!(popup_last_minutes_fmt), seconds / 60)
    }
}

pub(super) fn percent_history(
    ui: &mut Ui,
    readings: &MachineReadings,
    height: f32,
    value: impl Fn(&MeterPoint) -> f32,
    color: Color32,
    theme: &Theme,
) {
    section(ui, &history_title(readings), theme);
    let values: Vec<f32> = readings.points.iter().map(value).collect();
    let area = chart_area(ui, height);
    let series = heft_ui::HistorySeries {
        values: &values,
        max_val: 100.0,
        color,
    };
    heft_ui::paint_history(ui.painter(), area, &series, theme);
}

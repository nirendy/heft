use super::{Fact, render_fact};
use egui::{Align, Align2, Color32, FontId, Label, Layout, Pos2, Rect, RichText, Sense, Ui, Vec2};
use heft_core::AmountUnit;
use heft_core::resources::{ProcessInfo, TelemetryHistory};
use heft_ui::{
    Segment, Theme, card, cr, paint_segmented_bar, paint_segmented_ring, semibold, tr,
    truncate_text, with_alpha,
};

const NARROWEST_PAIR: f32 = 520.0;
const SHOWN_PROCESSES: usize = 10;
const PROCESS_ROW_HEIGHT: f32 = 28.0;
const NARROWEST_PROCESS_BARS: f32 = 460.0;
const OLDEST_PROCESSES_MS: i64 = 60_000;

pub(super) struct Part {
    pub label: &'static str,
    pub value: String,
    pub share: f32,
    pub color: Color32,
}

pub(super) struct Summary {
    pub title: String,
    pub note: String,
    pub used_pct: f32,
    pub parts: Vec<Part>,
    pub rest: (&'static str, String),
}

impl Summary {
    pub(super) fn show(&self, ui: &mut Ui, theme: &Theme) {
        let segments: Vec<Segment> = self
            .parts
            .iter()
            .map(|part| Segment {
                share: part.share,
                color: part.color,
            })
            .collect();
        card(ui, theme, |ui| {
            ui.horizontal(|ui| {
                let (ring, _) = ui.allocate_exact_size(Vec2::splat(92.0), Sense::hover());
                paint_segmented_ring(ui.painter(), ring.shrink(3.0), 8.0, &segments, theme);
                ui.painter().text(
                    ring.center(),
                    Align2::CENTER_CENTER,
                    format!(tr!(module_pct_fmt), self.used_pct),
                    FontId::new(18.0, semibold()),
                    theme.text,
                );
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.add_space(12.0);
                    let title = RichText::new(&self.title).size(14.0).color(theme.text);
                    let note = RichText::new(&self.note).size(12.0).color(theme.text_dim);
                    split_row(ui, title, note);
                    bar(ui, 10.0, &segments, theme);
                    ui.add_space(3.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        for part in &self.parts {
                            legend(ui, part.color, part.label, &part.value, theme);
                        }
                        legend(ui, theme.neutral, self.rest.0, &self.rest.1, theme);
                    });
                });
            });
        });
        ui.add_space(10.0);
    }
}

fn legend(ui: &mut Ui, color: Color32, label: &str, value: &str, theme: &Theme) {
    let (swatch, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().rect_filled(swatch, cr(2.5), color);
    ui.label(RichText::new(label).size(12.0).color(theme.text_dim));
    ui.label(RichText::new(value).size(12.5).strong().color(theme.text));
    ui.add_space(14.0);
}

fn split_row(ui: &mut Ui, left: RichText, right: RichText) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(Label::new(right).truncate());
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(Label::new(left).truncate());
            });
        });
    });
}

fn bar(ui: &mut Ui, height: f32, segments: &[Segment], theme: &Theme) {
    let size = Vec2::new(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    paint_segmented_bar(ui.painter(), rect, segments, theme);
}

pub(super) fn meter(
    ui: &mut Ui,
    label: &str,
    value: &str,
    share: f32,
    color: Color32,
    theme: &Theme,
) {
    ui.spacing_mut().item_spacing.y = 3.0;
    let label = RichText::new(label).size(12.0).color(theme.text_dim);
    let value = RichText::new(value).size(12.0).strong().color(theme.text);
    split_row(ui, label, value);
    bar(ui, 7.0, &[Segment { share, color }], theme);
    ui.add_space(5.0);
}

pub(super) fn section(ui: &mut Ui, title: &str, theme: &Theme, contents: impl FnOnce(&mut Ui)) {
    let title = RichText::new(title).size(13.5).strong();
    ui.label(title.color(theme.text));
    card(ui, theme, |ui| {
        ui.set_min_width(ui.available_width());
        contents(ui);
    });
    ui.add_space(10.0);
}

pub(super) fn fact_section(ui: &mut Ui, title: &str, facts: &[Fact], theme: &Theme) {
    if facts.is_empty() {
        return;
    }
    section(ui, title, theme, |ui| {
        for fact in facts {
            render_fact(ui, fact, theme);
        }
    });
}

pub(super) fn fact_sections(ui: &mut Ui, sections: &[(&str, Vec<Fact>)], theme: &Theme) {
    let filled: Vec<_> = sections
        .iter()
        .filter(|(_, facts)| !facts.is_empty())
        .collect();
    if filled.is_empty() {
        return;
    }
    let per_row = pair_columns(ui).min(filled.len());
    for row in filled.chunks(per_row) {
        ui.columns(per_row, |columns| {
            for (ui, (title, facts)) in columns.iter_mut().zip(row) {
                fact_section(ui, title, facts, theme);
            }
        });
    }
}

pub(super) fn pair_columns(ui: &Ui) -> usize {
    if ui.available_width() >= NARROWEST_PAIR {
        2
    } else {
        1
    }
}

pub(super) fn no_readings(ui: &mut Ui, message: &str, theme: &Theme) {
    card(ui, theme, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new(message).size(12.5).color(theme.text_dim));
    });
    ui.add_space(10.0);
}

pub(super) struct TopProcesses {
    pub amount: fn(&ProcessInfo) -> Option<u64>,
    pub unit: AmountUnit,
    pub whole: u64,
    pub color: Color32,
}

impl TopProcesses {
    pub(super) fn show(&self, ui: &mut Ui, history: &TelemetryHistory, theme: &Theme) {
        section(ui, tr!(module_top_processes), theme, |ui| {
            let dim = |text| RichText::new(text).size(12.0).color(theme.text_dim);
            let newest = history.latest().map_or(0, |sample| sample.timestamp_ms);
            let listed = history
                .iter()
                .rev()
                .take_while(|sample| newest - sample.timestamp_ms <= OLDEST_PROCESSES_MS)
                .find(|sample| !sample.processes.is_empty());
            let Some(listed) = listed else {
                ui.label(dim(tr!(module_reading_processes)));
                return;
            };
            let mut busiest: Vec<(&ProcessInfo, u64)> = listed
                .processes
                .iter()
                .filter_map(|process| Some((process, (self.amount)(process)?)))
                .filter(|(_, amount)| *amount > 0)
                .collect();
            let rank =
                |&(process, amount): &(&ProcessInfo, u64)| (std::cmp::Reverse(amount), process.pid);
            if busiest.len() > SHOWN_PROCESSES {
                busiest.select_nth_unstable_by_key(SHOWN_PROCESSES, rank);
                busiest.truncate(SHOWN_PROCESSES);
            }
            busiest.sort_unstable_by_key(rank);
            let Some((_, most)) = busiest.first() else {
                ui.label(dim(tr!(module_no_processes)));
                return;
            };
            let whole = self.whole.max(*most);
            ui.spacing_mut().item_spacing.y = 0.0;
            process_header(ui, theme);
            for (index, (process, amount)) in busiest.iter().enumerate() {
                let share = *amount as f32 / whole as f32;
                self.row(ui, index, process, *amount, share, theme);
            }
        });
    }

    fn row(
        &self,
        ui: &mut Ui,
        index: usize,
        process: &ProcessInfo,
        amount: u64,
        share: f32,
        theme: &Theme,
    ) {
        let columns = ProcessColumns::allocate(ui);
        let painter = ui.painter();
        if index.is_multiple_of(2) {
            let fill = with_alpha(theme.surface_hi, 0.6);
            painter.rect_filled(columns.rect, cr(4.0), fill);
        }
        let font = FontId::proportional(12.5);
        let name_width = columns.pid - columns.name - 10.0;
        let name = truncate_text(painter, &process.name, &font, name_width);
        columns.text(ui, &name, &process.pid.to_string(), font, theme.text);
        let y = columns.rect.center().y;
        ui.painter().text(
            Pos2::new(columns.value, y),
            Align2::RIGHT_CENTER,
            self.unit.format(amount),
            FontId::new(12.5, semibold()),
            theme.text,
        );
        if let Some((left, right)) = columns.bar {
            let bar = Rect::from_x_y_ranges(left..=right, y - 3.5..=y + 3.5);
            let color = self.color;
            paint_segmented_bar(ui.painter(), bar, &[Segment { share, color }], theme);
        }
        let hover = process.exe.as_deref().unwrap_or(&process.name);
        ui.interact(
            columns.rect,
            ui.scope_id().with(("top_process", process.pid)),
            Sense::hover(),
        )
        .on_hover_text(hover);
    }
}

struct ProcessColumns {
    rect: Rect,
    name: f32,
    pid: f32,
    bar: Option<(f32, f32)>,
    value: f32,
}

impl ProcessColumns {
    fn allocate(ui: &mut Ui) -> Self {
        let size = Vec2::new(ui.available_width(), PROCESS_ROW_HEIGHT);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let wide = rect.width() >= NARROWEST_PROCESS_BARS;
        let pid = rect.left() + rect.width() * if wide { 0.36 } else { 0.5 };
        let value = rect.right() - 10.0;
        Self {
            rect,
            name: rect.left() + 10.0,
            pid,
            bar: wide.then_some((pid + 64.0, value - 86.0)),
            value,
        }
    }

    fn text(&self, ui: &Ui, name: &str, pid: &str, font: FontId, color: Color32) {
        for (x, text) in [(self.name, name), (self.pid, pid)] {
            let place = Pos2::new(x, self.rect.center().y);
            ui.painter()
                .text(place, Align2::LEFT_CENTER, text, font.clone(), color);
        }
    }
}

fn process_header(ui: &mut Ui, theme: &Theme) {
    let columns = ProcessColumns::allocate(ui);
    let font = FontId::proportional(11.5);
    let color = theme.text_faint;
    columns.text(ui, tr!(module_process), tr!(pid), font.clone(), color);
    ui.painter().text(
        Pos2::new(columns.value, columns.rect.center().y),
        Align2::RIGHT_CENTER,
        tr!(popup_usage),
        font,
        color,
    );
}

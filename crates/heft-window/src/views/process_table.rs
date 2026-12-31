use crate::process_rows::{ProcessColumn, ProcessRow, ProcessSort, RowKey, RowsInput};
use crate::state::PaneState;
use crate::views::lens_bar::{LensChoice, LensPicker};
use crate::views::mark_editor::MarkTarget;
use crate::views::telemetry::{ProcessPanel, TelemetryAction};
use egui::{Color32, FontId, Key, RichText, Ui, Vec2};
use heft_core::Resource;
use heft_core::action::ProcessSignal;
use heft_core::resources::ProcessInfo;
use heft_core::safety::evaluate_process_safety;
use heft_lenses::LensConfig;
use heft_ui::readings::resource_color;
use heft_ui::{
    Cell, Column, DataTable, PillStyle, Theme, card, lerp_color, paint_triangle, pill_button, tr,
    with_alpha,
};
use std::time::{Duration, Instant};

const ROW_HEIGHT: f32 = 24.0;
const FOOTER_HEIGHT: f32 = 32.0;
const LOWEST_LIST: f32 = 70.0;
const INDENT: f32 = 14.0;
const FOLD_WIDTH: f32 = 14.0;
const ORDER_HOLD: Duration = Duration::from_millis(1500);
const BUSY_CPU_HUNDREDTHS: f32 = 10_000.0;
const QUIET_CPU_HUNDREDTHS: f32 = 800.0;
const QUIET_BYTES_PER_SEC: f32 = 10_000.0;
const BUSY_BYTES_PER_SEC: f32 = 10_000_000.0;
const LARGE_MEMORY_SHARE: f32 = 0.10;

fn column(id: ProcessColumn, title: &str, width: f32) -> Column<'_, ProcessColumn> {
    Column {
        id,
        title,
        width,
        grows: false,
        right_aligned: false,
        editable: false,
    }
}

fn columns<'a>(input: &ProcessPanel<'a>) -> Vec<Column<'a, ProcessColumn>> {
    let shown = input.shown;
    let name_width = if input.compact_split { 100.0 } else { 170.0 };
    let mut columns = vec![Column {
        grows: true,
        ..column(ProcessColumn::Name, tr!(name), name_width)
    }];
    if !shown.is_past() {
        columns.push(Column {
            right_aligned: true,
            ..column(ProcessColumn::Pid, tr!(pid), 66.0)
        });
    }
    if shown.usual.is_some() {
        columns.push(Column {
            right_aligned: true,
            ..column(ProcessColumn::Trend, tr!(change_column), 104.0)
        });
    } else if !shown.is_past() {
        columns.push(column(ProcessColumn::Trend, tr!(trend), 92.0));
    }
    let amounts = [
        (Resource::Cpu, tr!(cpu_2), 76.0),
        (Resource::Memory, tr!(memory), 92.0),
        (Resource::Network, tr!(network), 100.0),
    ];
    columns.extend(amounts.map(|(resource, title, width)| Column {
        right_aligned: true,
        ..column(ProcessColumn::Amount(resource), title, width)
    }));
    let lenses = input.lens_columns.iter();
    columns.extend(lenses.enumerate().map(|(index, name)| Column {
        editable: true,
        ..column(ProcessColumn::Lens(index), name, 122.0)
    }));
    if input.compact_split {
        columns.retain(|column| match column.id {
            ProcessColumn::Name => true,
            ProcessColumn::Trend => shown.usual.is_some(),
            ProcessColumn::Amount(resource) => resource == input.resource,
            ProcessColumn::Pid | ProcessColumn::Lens(_) => false,
        });
    }
    columns
}

fn least_change(resource: Resource) -> u64 {
    match resource {
        Resource::Cpu => 10,
        Resource::Network => 1 << 10,
        Resource::Memory | Resource::Disk => 1 << 20,
    }
}

fn heat(theme: &Theme, share: f32) -> Color32 {
    let share = share.clamp(0.0, 1.0);
    if share < 0.5 {
        lerp_color(theme.text, theme.warn, share * 2.0)
    } else {
        lerp_color(theme.warn, theme.danger, share * 2.0 - 1.0)
    }
}

fn paint_trend(cell: &Cell<'_>, row: &ProcessRow, floor: f32, color: Color32) {
    let peak = row.trend.iter().copied().fold(floor, f32::max);
    let rect = cell.rect.shrink2(Vec2::new(0.0, 5.0));
    let step = rect.width() / (row.trend.len().max(2) - 1) as f32;
    let points = row
        .trend
        .iter()
        .enumerate()
        .map(|(i, value)| {
            let height = rect.height() * value / peak;
            egui::pos2(rect.left() + i as f32 * step, rect.bottom() - height)
        })
        .collect();
    cell.painter
        .add(egui::Shape::line(points, egui::Stroke::new(1.3_f32, color)));
}

fn paint_cell(
    cell: &Cell<'_>,
    column: ProcessColumn,
    row: &ProcessRow,
    has_folds: bool,
    input: &ProcessPanel<'_>,
    theme: &Theme,
) {
    let numbers = FontId::monospace(11.5);
    let words = FontId::proportional(12.5);
    match column {
        ProcessColumn::Name => {
            let left = cell.rect.left() + row.depth as f32 * INDENT;
            if let Some(open) = row.expanded {
                let angle = if open {
                    std::f32::consts::FRAC_PI_2
                } else {
                    0.0
                };
                let center = egui::pos2(left + 4.0, cell.rect.center().y);
                paint_triangle(cell.painter, center, 4.0, angle, theme.text_dim);
            }
            let fold = if has_folds { FOLD_WIDTH } else { 0.0 };
            cell.text_from(left + fold, &row.name, words, theme.text);
        }
        ProcessColumn::Pid => cell.text(&row.pid_text, numbers, theme.text_faint),
        ProcessColumn::Trend if let Some(change) = row.change => {
            let is_small = change.unsigned_abs() < least_change(input.resource);
            let shown = if is_small { 0 } else { change };
            let text = match shown {
                0 => tr!(no_change).to_owned(),
                _ => input.resource.unit().format_change(shown),
            };
            let color = match shown {
                0 => theme.text_faint,
                1.. => theme.growth_color(),
                _ => theme.shrink_color(),
            };
            cell.text(&text, numbers, color);
        }
        ProcessColumn::Trend => {
            let floor = match input.resource {
                Resource::Cpu => QUIET_CPU_HUNDREDTHS,
                Resource::Network => QUIET_BYTES_PER_SEC,
                Resource::Disk | Resource::Memory => 1.0,
            };
            let color = resource_color(input.resource, theme);
            paint_trend(cell, row, floor, with_alpha(color, 0.85));
        }
        ProcessColumn::Amount(resource) => {
            let busy = match resource {
                Resource::Cpu => BUSY_CPU_HUNDREDTHS,
                Resource::Network => BUSY_BYTES_PER_SEC,
                Resource::Disk | Resource::Memory => {
                    input.shown.sample.memory.total_bytes as f32 * LARGE_MEMORY_SHARE
                }
            };
            let amount = row.amount(resource);
            let share = amount.value as f32 / busy.max(1.0);
            cell.text(&amount.text, numbers, heat(theme, share));
        }
        ProcessColumn::Lens(index) => {
            let name = input.lens_columns.get(index);
            if let Some(mark) = name.and_then(|name| row.marks.get(name)) {
                cell.mark(mark, words, theme);
            }
        }
    }
}

pub(super) fn signal_request(process: &ProcessInfo, signal: ProcessSignal) -> TelemetryAction {
    TelemetryAction::RequestSignal {
        proc_info: process.clone(),
        signal,
    }
}

pub(super) fn step_selection(ui: &Ui, current: Option<usize>, count: usize) -> Option<usize> {
    let page = 15;
    let last = count.checked_sub(1)?;
    ui.input(|i| {
        let pressed = |keys: &[Key]| keys.iter().any(|&key| i.key_pressed(key));
        if pressed(&[Key::ArrowDown, Key::J]) {
            Some(current.map_or(0, |row| (row + 1).min(last)))
        } else if pressed(&[Key::ArrowUp, Key::K]) {
            Some(current.map_or(last, |row| row.saturating_sub(1)))
        } else if pressed(&[Key::PageDown]) {
            Some(current.map_or(0, |row| (row + page).min(last)))
        } else if pressed(&[Key::PageUp]) {
            Some(current.map_or(0, |row| row.saturating_sub(page)))
        } else if pressed(&[Key::Home]) {
            Some(0)
        } else if pressed(&[Key::End]) {
            Some(last)
        } else {
            None
        }
    })
}

pub fn render_process_table(
    ui: &mut Ui,
    pane: &mut PaneState,
    input: &ProcessPanel<'_>,
    theme: &Theme,
) -> Option<TelemetryAction> {
    let (tree, _) = pane.process_tree(
        input.shown,
        input.engine,
        input.resource,
        input.lens_columns,
    );
    let root = pane.process_root(&tree);
    let mut table = std::mem::take(&mut pane.process_rows);
    let reveal = input.reveal;
    if reveal && let Some(id) = pane.selected_process() {
        table.reveal(id, &tree);
    }
    let columns = columns(input);
    let mut sort = pane.sorted_by(input.resource);
    if !columns.iter().any(|column| column.id == sort.column) {
        sort = ProcessSort::by(ProcessColumn::Amount(input.resource));
    }
    table.refresh(&RowsInput {
        snap: &input.shown.sample,
        sample: input.shown.key,
        usual: input.shown.usual.as_ref().map(|usual| usual.as_slice()),
        history: input.history,
        resource: input.resource,
        layout: pane.process_grouping(input.resource),
        version: pane.proc_tree_version,
        tree: &tree,
        root,
        sort,
        lenses: input.lens_columns,
        hold_order: pane
            .order_held_until
            .is_some_and(|until| Instant::now() < until),
    });
    let has_folds = table.rows().iter().any(|row| row.expanded.is_some());
    let mut action = None;
    let mut toggled = None;
    let mut selected = pane
        .selected_row
        .as_ref()
        .and_then(|key| table.rows().iter().position(|row| &row.key == key));
    let mut scroll_to = None;

    let listens = input.takes_keys;
    if listens && let Some(row) = step_selection(ui, selected, table.rows().len()) {
        selected = Some(row);
        scroll_to = Some(row);
        pane.order_held_until = Some(Instant::now() + ORDER_HOLD);
    }
    if listens && let Some(row) = selected.map(|row| &table.rows()[row]) {
        let (open, close, flip) = ui.input(|i| {
            (
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::Enter),
            )
        });
        if row
            .expanded
            .is_some_and(|expanded| flip || (expanded && close) || (!expanded && open))
        {
            toggled = Some(row.key.clone());
        }
    }

    card(ui, theme, |ui| {
        let size = Vec2::new(
            ui.available_width(),
            (ui.available_height() - FOOTER_HEIGHT).max(LOWEST_LIST),
        );
        let output = ui
            .allocate_ui(size, |ui| {
                DataTable {
                    columns: &columns,
                    sorted_by: Some((sort.column, sort.descending)),
                    row_count: table.rows().len(),
                    row_height: ROW_HEIGHT,
                    is_selected: &|row| selected == Some(row),
                    is_editable: &|row| process_of(&table.rows()[row], input).is_some(),
                    scroll_to: scroll_to.or(selected.filter(|_| reveal)),
                }
                .show(
                    ui,
                    theme,
                    |row, column, cell| {
                        paint_cell(&cell, column, &table.rows()[row], has_folds, input, theme);
                    },
                    |row, ui| {
                        let row = &table.rows()[row];
                        if let Some(process) = process_of(row, input) {
                            let is_past = input.shown.is_past();
                            if let Some(chosen) = process_menu(ui, process, is_past) {
                                action = Some(chosen);
                            }
                        } else if let Some(open) = row.expanded {
                            let label = if open {
                                tr!(collapse_group)
                            } else {
                                tr!(expand_group)
                            };
                            if ui.button(label).clicked() {
                                toggled = Some(row.key.clone());
                                ui.close();
                            }
                        }
                    },
                )
            })
            .inner;
        if let Some(column) = output.clicked_header {
            pane.sort_by(input.resource, sort.clicked(column));
        }
        if let Some((row, ProcessColumn::Lens(index))) = output.edited_cell
            && let Some(dimension) = input.lens_columns.get(index)
            && let Some(process) = process_of(&table.rows()[row], input)
        {
            action = Some(TelemetryAction::EditMark {
                dimension: dimension.clone(),
                target: MarkTarget::Process(Box::new(process.clone()), input.resource),
            });
        }
        if let Some((row, pos)) = output.clicked_row {
            selected = Some(row);
            let clicked = &table.rows()[row];
            let fold_edge = ui.min_rect().left() + 8.0 + clicked.depth as f32 * INDENT + FOLD_WIDTH;
            if clicked.expanded.is_some()
                && pos.is_some_and(|pos| pos.x <= fold_edge)
                && ui.input(|i| i.pointer.primary_released())
            {
                toggled = Some(clicked.key.clone());
            }
        }
        if let Some(row) = output.double_clicked_row.map(|row| &table.rows()[row])
            && row.expanded.is_some()
        {
            toggled = Some(row.key.clone());
        }
        let pointer_moved = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
        if output.hovered && pointer_moved {
            pane.order_held_until = Some(Instant::now() + ORDER_HOLD);
        }

        let chosen = selected.map(|row| &table.rows()[row]);
        if let Some(row) = chosen
            && (scroll_to.is_some() || output.clicked_row.is_some())
        {
            pane.selected_row = Some(row.key.clone());
        }
        if let Some(chosen) = render_footer(ui, chosen, input, theme) {
            action = Some(chosen);
        }
    });

    if let Some(key) = toggled {
        table.toggle(&key);
    }
    pane.process_rows = table;
    action
}

fn process_of<'a>(row: &ProcessRow, input: &ProcessPanel<'a>) -> Option<&'a ProcessInfo> {
    match (&row.key, row.expanded) {
        (RowKey::Group(_), _) | (RowKey::Process(_), Some(false)) => None,
        (RowKey::Process(_), _) => input.shown.sample.processes.get(row.index),
    }
}

fn process_menu(ui: &mut Ui, process: &ProcessInfo, is_past: bool) -> Option<TelemetryAction> {
    let mut action = None;
    if !is_past {
        if ui.button(tr!(copy_pid)).clicked() {
            ui.ctx().copy_text(process.pid.to_string());
            ui.close();
        }
        if !evaluate_process_safety(process).is_protected() {
            ui.separator();
            ui.menu_button(tr!(process_signals), |ui| {
                egui::ScrollArea::vertical()
                    .max_height(300.0)
                    .show(ui, |ui| {
                        for &signal in ProcessSignal::OTHER {
                            if ui.button(signal.symbol()).clicked() {
                                action = Some(signal_request(process, signal));
                                ui.close();
                            }
                        }
                    });
            });
            for (label, signal) in [
                (tr!(terminate), ProcessSignal::Terminate),
                (tr!(force_kill), ProcessSignal::Kill),
            ] {
                if ui.button(label).clicked() {
                    action = Some(signal_request(process, signal));
                    ui.close();
                }
            }
        }
    }
    if let Some(exe) = &process.exe
        && ui.button(tr!(copy_path)).clicked()
    {
        ui.ctx().copy_text(exe.to_string());
        ui.close();
    }
    action
}

fn render_footer(
    ui: &mut Ui,
    chosen: Option<&ProcessRow>,
    input: &ProcessPanel<'_>,
    theme: &Theme,
) -> Option<TelemetryAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        let summary = match chosen {
            Some(row) => format!("{}  {}", row.name, row.pid_text),
            None => format!(
                tr!(processes_total_fmt),
                count = input.shown.sample.processes.len()
            ),
        };
        let selected = chosen
            .filter(|_| !input.shown.is_past())
            .and_then(|row| process_of(row, input));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut reason = None;
            if let Some(process) = selected {
                let safety = evaluate_process_safety(process);
                reason = heft_ui::action_text::safety(&safety);
                if !safety.is_protected() && ui.available_width() > 280. {
                    for (label, signal, style) in [
                        (tr!(force_kill), ProcessSignal::Kill, PillStyle::Danger),
                        (tr!(terminate), ProcessSignal::Terminate, PillStyle::Subtle),
                    ] {
                        let id = ui.scope_id().with(("footer", label));
                        if pill_button(ui, id, label, false, style, theme).clicked() {
                            action = Some(signal_request(process, signal));
                        }
                    }
                }
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if let Some(reason) = reason {
                    let warning = RichText::new(reason).size(11.5).color(theme.warn);
                    ui.add(egui::Label::new(warning).truncate())
                        .on_hover_text(&summary);
                }
                if ui.available_width() > 40. {
                    let label = RichText::new(summary).size(12.0).color(theme.text_dim);
                    ui.add(egui::Label::new(label).truncate());
                }
            });
        });
    });
    action
}

pub fn process_column_choice(
    ui: &mut Ui,
    lenses: &LensConfig,
    resource: Resource,
    shown: &[String],
    theme: &Theme,
) -> Option<TelemetryAction> {
    let picker = LensPicker {
        lenses,
        resource,
        selected: shown,
        left_out: &[],
        audit: None,
    };
    match picker.show(ui, tr!(lens_columns), theme, |_| {}).1? {
        LensChoice::Set {
            dimension,
            selected,
        } => Some(TelemetryAction::HideColumn {
            dimension,
            hidden: !selected,
        }),
        LensChoice::New => Some(TelemetryAction::NewLens),
    }
}

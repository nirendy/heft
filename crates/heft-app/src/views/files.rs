use crate::files::{FileColumn, FilesState, parent_of};
use crate::state::HostRuntimeState;
use crate::views::path_menu::{PathCommand, PathMenu};
use crate::views::process_table::step_selection;
use chrono::{Datelike, Local, TimeZone};
use egui::{Event, FontId, Key, Modifiers, Rect, RichText, Ui, Vec2};
use heft_application::BrowseRow;
use heft_core::format::{expand_home, format_bytes};
use heft_core::listing::{EntryKind, ListError};
use heft_core::tree::DiskTree;
use heft_lenses::{LensConfig, ResourceKind};
use heft_ui::{
    Cell, Column, DataTable, IconKind, PillStyle, Theme, card, cr, icon_button, paint_icon,
    pill_button, tr, with_alpha,
};
use std::time::Duration;

const ROW_HEIGHT: f32 = 25.0;
const FOOTER_HEIGHT: f32 = 46.0;
const SIDEBAR_WIDTH: f32 = 196.0;
const ICON_WIDTH: f32 = 20.0;
const SPINNER_AFTER: Duration = Duration::from_millis(200);
const HOME_FOLDERS: [&str; 5] = ["Desktop", "Documents", "Downloads", "Library", "repos"];

pub enum FilesAction {
    Command(PathCommand),
    Scan(String),
    CancelScan,
    OpenPrivacySettings,
}

pub struct FilesView<'a> {
    pub host: &'a HostRuntimeState,
    pub lenses: &'a LensConfig,
    pub sizes: Option<&'a DiskTree>,
    pub listens: bool,
}

pub fn render_files(
    ui: &mut Ui,
    files: &mut FilesState,
    view: &FilesView<'_>,
    theme: &Theme,
) -> Option<FilesAction> {
    let mut action = if view.listens {
        handle_keys(ui, files)
    } else {
        None
    };
    render_toolbar(ui, files, view, theme);
    ui.add_space(6.0);
    egui::Panel::left("files_sidebar")
        .resizable(false)
        .exact_size(SIDEBAR_WIDTH)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    render_places(ui, files, view, theme);
                    ui.add_space(10.0);
                    render_facets(ui, files, view, theme);
                });
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            left: 10,
            ..Default::default()
        }))
        .show(ui, |ui| {
            if !files.filters.is_empty() {
                render_active_filters(ui, files, view, theme);
                ui.add_space(6.0);
            }
            if let Some(chosen) = render_table(ui, files, view, theme) {
                action = Some(chosen);
            }
        });
    action
}

fn open_row(files: &mut FilesState, row: &BrowseRow) -> Option<FilesAction> {
    if row.entry.leads_to_folder() && !row.entry.is_app() {
        files.open_folder(&row.entry.path);
        None
    } else {
        let path = row.entry.path.clone();
        Some(FilesAction::Command(PathCommand::Open(path)))
    }
}

fn handle_keys(ui: &mut Ui, files: &mut FilesState) -> Option<FilesAction> {
    if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L)) {
        files.address = Some(files.folder.clone());
    }
    if ui.ctx().egui_wants_keyboard_input() {
        return None;
    }
    let cursor = files.cursor.as_deref().and_then(|p| files.position(p));
    let pressed = |modifiers: Modifiers, key: Key| ui.input_mut(|i| i.consume_key(modifiers, key));
    if pressed(Modifiers::COMMAND, Key::ArrowUp) || pressed(Modifiers::NONE, Key::ArrowLeft) {
        files.go_up();
    } else if pressed(Modifiers::COMMAND, Key::Backspace) {
        if files.selection().next().is_some() {
            return Some(FilesAction::Command(PathCommand::Trash));
        }
    } else if pressed(Modifiers::NONE, Key::Backspace) {
        files.go_up();
    } else if pressed(Modifiers::COMMAND, Key::A) {
        files.select_all();
    } else if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Period) {
        files.show_hidden = !files.show_hidden;
        files.arrange();
    } else if pressed(Modifiers::COMMAND, Key::ArrowDown)
        || pressed(Modifiers::NONE, Key::ArrowRight)
        || pressed(Modifiers::NONE, Key::Enter)
    {
        if let Some(row) = cursor.map(|index| files.row(index).clone()) {
            return open_row(files, &row);
        }
    } else if let Some(next) = step_selection(ui, cursor, files.len()) {
        if ui.input(|i| i.modifiers.shift) {
            files.extend_to(next);
        } else {
            let path = files.row(next).entry.path.clone();
            files.select_only(&path);
        }
    }
    let copies = ui.input(|i| i.events.iter().any(|event| matches!(event, Event::Copy)));
    if copies && files.selection().next().is_some() {
        let paths: Vec<_> = files.selection().map(|r| r.entry.path.as_str()).collect();
        ui.ctx().copy_text(paths.join("\n"));
    }
    None
}

fn render_toolbar(ui: &mut Ui, files: &mut FilesState, view: &FilesView<'_>, theme: &Theme) {
    ui.horizontal(|ui| {
        if ui
            .add_enabled(files.can_go_back(), egui::Button::new("◀"))
            .on_hover_text(tr!(previous_folder))
            .clicked()
        {
            files.go_back();
        }
        if ui
            .add_enabled(files.can_go_forward(), egui::Button::new("▶"))
            .on_hover_text(tr!(next_folder))
            .clicked()
        {
            files.go_forward();
        }
        if ui
            .add_enabled(parent_of(&files.folder).is_some(), egui::Button::new("▲"))
            .on_hover_text(tr!(up_folder))
            .clicked()
        {
            files.go_up();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            render_column_choice(ui, files, view);
            if ui
                .checkbox(&mut files.show_hidden, tr!(show_dotfiles))
                .changed()
            {
                files.arrange();
            }
            let filter = ui.add(
                egui::TextEdit::singleline(&mut files.query)
                    .id_salt("files_filter")
                    .hint_text(tr!(filter_folder))
                    .desired_width(160.0),
            );
            if view.listens
                && !ui.ctx().egui_wants_keyboard_input()
                && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Slash))
            {
                filter.request_focus();
            }
            if filter.changed() {
                files.arrange();
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                render_address(ui, files, view, theme);
            });
        });
    });
}

fn render_column_choice(ui: &mut Ui, files: &mut FilesState, view: &FilesView<'_>) {
    ui.menu_button(tr!(lens_columns), |ui| {
        for dim in disk_dimensions(view.lenses) {
            let mut shown = files.lens_columns.contains(&dim.dimension);
            if ui.checkbox(&mut shown, &dim.dimension).changed() {
                files.toggle_column(&dim.dimension);
            }
        }
    });
}

fn render_address(ui: &mut Ui, files: &mut FilesState, view: &FilesView<'_>, theme: &Theme) {
    if let Some(mut address) = files.address.take() {
        let field = ui.add(
            egui::TextEdit::singleline(&mut address)
                .id_salt("files_address")
                .hint_text(tr!(path_to_open))
                .desired_width(f32::INFINITY),
        );
        if !field.has_focus() && !field.lost_focus() {
            field.request_focus();
        }
        if !field.lost_focus() {
            files.address = Some(address);
        } else if ui.input(|i| i.key_pressed(Key::Enter)) && !address.trim().is_empty() {
            files.open_folder(&expand_home(address.trim(), &view.lenses.home));
        }
        return;
    }
    let home = view.lenses.home.as_str();
    let mut crumbs: Vec<(String, String)> = Vec::new();
    let mut path = files.folder.as_str();
    loop {
        if path == home {
            crumbs.push((path.to_owned(), tr!(home_folder).to_owned()));
            break;
        }
        let name = path.rsplit('/').next().filter(|name| !name.is_empty());
        crumbs.push((path.to_owned(), name.unwrap_or("/").to_owned()));
        let Some(parent) = parent_of(path) else {
            break;
        };
        path = parent;
    }
    let mut target = None;
    egui::ScrollArea::horizontal()
        .id_salt("files_crumbs")
        .stick_to_right(true)
        .max_width((ui.available_width() - 34.0).max(60.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for (index, (path, name)) in crumbs.iter().enumerate().rev() {
                let is_last = index == 0;
                let color = if is_last { theme.text } else { theme.text_dim };
                let text = RichText::new(name).size(13.0).color(color);
                let text = if is_last { text.strong() } else { text };
                if ui.add(egui::Button::new(text).frame(false)).clicked() {
                    target = Some(path.clone());
                }
                if !is_last {
                    ui.label(RichText::new("›").color(theme.text_faint));
                }
            }
        });
    let id = ui.scope_id().with("edit_address");
    if icon_button(
        ui,
        id,
        IconKind::Edit,
        22.0,
        false,
        tr!(edit_address),
        theme,
    )
    .clicked()
    {
        files.address = Some(files.folder.clone());
    }
    if let Some(folder) = target {
        files.open_folder(&folder);
    }
}

struct SideRow<'a> {
    label: &'a str,
    detail: &'a str,
    active: bool,
    indent: f32,
}

fn side_row(
    ui: &mut Ui,
    row: &SideRow<'_>,
    theme: &Theme,
    paint_symbol: impl FnOnce(&Ui, Rect),
) -> egui::Response {
    let size = Vec2::new(ui.available_width(), 23.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = if row.active {
        with_alpha(theme.accent, 0.24)
    } else if response.hovered() {
        theme.surface_hi
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, cr(6.0), fill);
    let symbol = Rect::from_min_size(
        rect.left_top() + Vec2::new(6.0 + row.indent, 5.0),
        Vec2::splat(13.0),
    );
    paint_symbol(ui, symbol);
    let inner = rect.shrink2(Vec2::new(6.0, 0.0));
    let color = if row.active {
        theme.text
    } else {
        theme.text_dim
    };
    let detail = ui.painter().text(
        inner.right_center(),
        egui::Align2::RIGHT_CENTER,
        row.detail,
        FontId::monospace(10.5),
        theme.text_faint,
    );
    let end = if row.detail.is_empty() {
        inner.right()
    } else {
        detail.left() - 6.0
    };
    Cell {
        rect: Rect::from_min_max(
            egui::pos2(symbol.right() + 6.0, rect.top()),
            egui::pos2(end, rect.bottom()),
        ),
        right_aligned: false,
        painter: ui.painter(),
    }
    .text(row.label, FontId::proportional(12.5), color);
    response
}

fn heading(ui: &mut Ui, text: &str, theme: &Theme) -> egui::Response {
    ui.label(
        RichText::new(text)
            .size(11.0)
            .strong()
            .color(theme.text_faint),
    )
}

fn render_places(ui: &mut Ui, files: &mut FilesState, view: &FilesView<'_>, theme: &Theme) {
    heading(ui, tr!(places), theme);
    let home = &view.lenses.home;
    let mut places = vec![(home.clone(), tr!(home_folder), IconKind::HostLocal)];
    places.extend(
        HOME_FOLDERS
            .iter()
            .map(|name| (format!("{home}/{name}"), *name, IconKind::Folder)),
    );
    places.push(("/Applications".into(), "Applications", IconKind::Folder));
    let volumes = view
        .host
        .telemetry_history
        .latest()
        .map(|sample| sample.volumes.as_slice())
        .unwrap_or_default();
    let visible = |mount: &str| !mount.starts_with("/System/");
    places.extend(
        volumes
            .iter()
            .filter(|volume| visible(&volume.mount_point))
            .map(|volume| {
                let mount = volume.mount_point.as_str();
                let folder = mount.rsplit('/').next().filter(|name| !name.is_empty());
                let name = folder.unwrap_or(&volume.name);
                (mount.to_owned(), name, IconKind::Disk)
            }),
    );
    let mut target = None;
    for (path, label, icon) in &places {
        let row = SideRow {
            label,
            detail: "",
            active: files.folder == *path,
            indent: 0.0,
        };
        let clicked = side_row(ui, &row, theme, |ui, rect| {
            paint_icon(ui.painter(), rect, *icon, theme.text_dim, 1.3);
        })
        .on_hover_text(path)
        .clicked();
        if clicked {
            target = Some(path.clone());
        }
    }
    if let Some(path) = target {
        files.open_folder(&path);
    }
}

fn disk_dimensions(lenses: &LensConfig) -> impl Iterator<Item = &heft_lenses::DimensionDef> {
    lenses
        .dimensions
        .iter()
        .filter(|dim| dim.applies_to(ResourceKind::Disk))
}

fn render_facets(ui: &mut Ui, files: &mut FilesState, view: &FilesView<'_>, theme: &Theme) {
    heading(ui, tr!(lens_filters), theme).on_hover_text(tr!(lens_filters_hint));
    let audit = view.host.scan.audit();
    let mut chosen: Option<(String, Option<String>)> = None;
    for (index, dim) in disk_dimensions(view.lenses).enumerate() {
        let name = &dim.dimension;
        let title = RichText::new(name).size(12.5).color(theme.text);
        egui::CollapsingHeader::new(title)
            .id_salt(("facet", name))
            .default_open(index == 0)
            .show_unindented(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let measured = audit.and_then(|audit| {
                    let same = |d: &&heft_lenses::DimensionCoverage| d.dimension == *name;
                    audit.dimensions.iter().find(same)
                });
                let marks: Vec<(Option<&str>, String)> = match measured {
                    Some(coverage) => coverage
                        .mark_totals
                        .iter()
                        .map(|(mark, bytes, _)| (mark.as_deref(), format_bytes(*bytes)))
                        .collect(),
                    None => dim
                        .known_marks()
                        .into_iter()
                        .map(|mark| (Some(mark), String::new()))
                        .collect(),
                };
                for (mark, detail) in &marks {
                    let active = files
                        .filters
                        .get(name)
                        .is_some_and(|current| current.as_deref() == *mark);
                    let row = SideRow {
                        label: mark.unwrap_or(tr!(unmarked)),
                        detail,
                        active,
                        indent: 6.0,
                    };
                    let color = mark.map_or(theme.text_faint, |mark| theme.key_color(mark, 0));
                    let response = side_row(ui, &row, theme, |ui, rect| {
                        ui.painter().circle_filled(rect.center(), 3.6, color);
                    });
                    if response.clicked() {
                        chosen = Some((name.clone(), mark.map(str::to_owned)));
                    }
                }
            });
    }
    if let Some((dimension, mark)) = chosen {
        files.toggle_filter(&dimension, mark.as_deref());
    }
}

fn render_active_filters(ui: &mut Ui, files: &mut FilesState, view: &FilesView<'_>, theme: &Theme) {
    ui.horizontal_wrapped(|ui| {
        let covered = view
            .sizes
            .is_some_and(|tree| tree.find_by_path(&files.folder).is_some());
        for (gather, label) in [(false, tr!(folders)), (true, tr!(matching_places))] {
            let id = ui.scope_id().with(("files_layout", gather));
            let hint = if covered {
                tr!(matching_places_hint)
            } else {
                tr!(matching_places_need_scan)
            };
            ui.add_enabled_ui(covered || !gather, |ui| {
                let active = files.gather == gather;
                let button = pill_button(ui, id, label, active, PillStyle::Subtle, theme);
                let button = if gather {
                    button.on_hover_text(hint).on_disabled_hover_text(hint)
                } else {
                    button
                };
                if button.clicked() {
                    files.gather = gather;
                }
            });
        }
        ui.separator();
        let mut dropped = None;
        for (dimension, mark) in &files.filters {
            let label = format!(
                "{dimension}: {}  ×",
                mark.as_deref().unwrap_or(tr!(unmarked))
            );
            let color = theme.key_color(mark.as_deref().unwrap_or(dimension), 0);
            let chip = egui::Button::new(RichText::new(label).size(12.0).color(theme.text))
                .fill(with_alpha(color, 0.24))
                .corner_radius(cr(12.0));
            if ui
                .add(chip)
                .on_hover_text(tr!(click_to_clear_filter))
                .clicked()
            {
                dropped = Some(dimension.clone());
            }
        }
        if let Some(dimension) = dropped {
            files.filters.remove(&dimension);
        }
        if files
            .waiting_for()
            .is_some_and(|since| since >= SPINNER_AFTER)
        {
            ui.spinner();
        } else if files.waiting_for().is_some() {
            ui.ctx().request_repaint_after(SPINNER_AFTER);
        }
        if files.filters.len() > 1 && ui.button(tr!(clear_filters)).clicked() {
            files.filters.clear();
        }
        files.gather &= covered && !files.filters.is_empty();
    });
}

fn columns(lens_columns: &[String]) -> Vec<Column<'_, FileColumn>> {
    let column = |id, title, width| Column {
        id,
        title,
        width,
        grows: false,
        right_aligned: false,
        drop_order: 0,
    };
    let mut columns = vec![
        Column {
            grows: true,
            ..column(FileColumn::Name, tr!(name), 220.0)
        },
        Column {
            right_aligned: true,
            ..column(FileColumn::Size, tr!(size), 112.0)
        },
        Column {
            drop_order: 1,
            ..column(FileColumn::Modified, tr!(modified), 116.0)
        },
    ];
    columns.extend(lens_columns.iter().enumerate().map(|(index, name)| Column {
        drop_order: u8::try_from(index + 2).unwrap_or(u8::MAX),
        ..column(FileColumn::Lens(index), name.as_str(), 128.0)
    }));
    columns
}

fn date_text(seconds: i64) -> String {
    let Some(time) = Local.timestamp_opt(seconds, 0).single() else {
        return String::new();
    };
    let format = if time.year() == Local::now().year() {
        "%d %b %H:%M"
    } else {
        "%d %b %Y"
    };
    time.format(format).to_string()
}

fn paint_cell(
    cell: &Cell<'_>,
    column: FileColumn,
    row: &BrowseRow,
    largest: u64,
    files: &FilesState,
    theme: &Theme,
) {
    let words = FontId::proportional(13.0);
    match column {
        FileColumn::Name => {
            let icon = Rect::from_center_size(
                egui::pos2(cell.rect.left() + 7.0, cell.rect.center().y),
                Vec2::splat(14.0),
            );
            if row.entry.leads_to_folder() {
                paint_icon(cell.painter, icon, IconKind::Folder, theme.accent, 1.4);
            } else {
                cell.painter.rect_stroke(
                    Rect::from_center_size(icon.center(), Vec2::new(8.5, 11.0)),
                    cr(1.5),
                    egui::Stroke::new(1.2_f32, theme.text_faint),
                    egui::StrokeKind::Inside,
                );
            }
            let color = if row.entry.is_hidden() {
                theme.text_dim
            } else {
                theme.text
            };
            let place = files.gather.then(|| {
                let below = row.entry.path.strip_prefix(&files.folder);
                below.map(|path| path.trim_start_matches('/'))
            });
            let name = place.flatten().unwrap_or(&row.entry.name);
            let left = cell.rect.left() + ICON_WIDTH;
            if matches!(row.entry.kind, EntryKind::Link { .. }) {
                cell.text_from(left, &format!("{name}  ↗"), words, theme.text_dim);
            } else {
                cell.text_from(left, name, words, color);
            }
        }
        FileColumn::Size => {
            let Some(bytes) = row.bytes else {
                if row.entry.kind == EntryKind::Folder {
                    cell.text(
                        tr!(not_scanned),
                        FontId::proportional(11.0),
                        theme.text_faint,
                    );
                }
                return;
            };
            let share = bytes as f32 / largest.max(1) as f32;
            let bar = Rect::from_min_max(
                egui::pos2(
                    cell.rect.right() - cell.rect.width() * share,
                    cell.rect.top() + 4.0,
                ),
                egui::pos2(cell.rect.right() + 4.0, cell.rect.bottom() - 4.0),
            );
            cell.painter
                .rect_filled(bar, cr(3.0), with_alpha(theme.accent, 0.20));
            cell.text(&format_bytes(bytes), FontId::monospace(11.5), theme.text);
        }
        FileColumn::Modified => {
            let text = date_text(row.entry.modified);
            cell.text(&text, FontId::proportional(12.0), theme.text_dim);
        }
        FileColumn::Lens(index) => {
            let mark = files.lens_columns.get(index);
            if let Some(mark) = mark.and_then(|name| row.marks.get(name)) {
                cell.mark(mark, FontId::proportional(12.0), theme);
            }
        }
    }
}

fn render_table(
    ui: &mut Ui,
    files: &mut FilesState,
    view: &FilesView<'_>,
    theme: &Theme,
) -> Option<FilesAction> {
    let mut action = None;
    card(ui, theme, |ui| {
        if let Some(chosen) = render_status(ui, files, theme) {
            action = chosen;
            return;
        }
        let largest = files.shown().filter_map(|row| row.bytes).max().unwrap_or(1);
        let chosen: Vec<String> = files.selection().map(|r| r.entry.path.clone()).collect();
        let cursor = files.cursor.as_deref().and_then(|p| files.position(p));
        let scroll = std::mem::take(&mut files.scroll_to_cursor);
        let size = Vec2::new(
            ui.available_width(),
            (ui.available_height() - FOOTER_HEIGHT).max(ROW_HEIGHT * 4.0),
        );
        let mut command = None;
        let output = ui
            .allocate_ui(size, |ui| {
                DataTable {
                    columns: &columns(&files.lens_columns),
                    sorted_by: Some(files.sort),
                    row_count: files.len(),
                    row_height: ROW_HEIGHT,
                    is_selected: &|row| files.selected.contains(&files.row(row).entry.path),
                    scroll_to: cursor.filter(|_| scroll),
                }
                .show(
                    ui,
                    theme,
                    |row, column, cell| {
                        paint_cell(&cell, column, files.row(row), largest, files, theme);
                    },
                    |row, ui| {
                        let row = files.row(row);
                        let menu = PathMenu {
                            paths: if chosen.contains(&row.entry.path) {
                                &chosen
                            } else {
                                std::slice::from_ref(&row.entry.path)
                            },
                            marks: &row.marks,
                            lenses: view.lenses,
                            is_local: true,
                            is_app: row.entry.is_app(),
                            in_files: true,
                        };
                        if let Some(picked) = menu.show(ui) {
                            command = Some(picked);
                        }
                    },
                )
            })
            .inner;

        if let Some(column) = output.clicked_header {
            files.sort_by(column);
        }
        if let Some((row, _)) = output.clicked_row {
            let path = files.row(row).entry.path.clone();
            let (modifiers, secondary) =
                ui.input(|i| (i.modifiers, i.pointer.secondary_released()));
            if secondary && files.selected.contains(&path) {
                files.cursor = Some(path);
            } else if modifiers.command {
                files.toggle_selected(&path);
            } else if modifiers.shift {
                files.extend_to(row);
            } else {
                files.select_only(&path);
            }
        }
        if let Some(row) = output.double_clicked_row {
            let row = files.row(row).clone();
            action = open_row(files, &row);
        }
        match command {
            Some(PathCommand::Open(path)) => {
                let row = files.position(&path).map(|row| files.row(row).clone());
                action = row.and_then(|row| open_row(files, &row));
            }
            Some(command) => action = Some(FilesAction::Command(command)),
            None => {}
        }
        ui.add_space(6.0);
        if let Some(chosen) = render_footer(ui, files, view, theme) {
            action = Some(chosen);
        }
    });
    action
}

fn render_status(ui: &mut Ui, files: &FilesState, theme: &Theme) -> Option<Option<FilesAction>> {
    if files.len() > 0 {
        return None;
    }
    let waiting = files.waiting_for();
    if waiting.is_some_and(|since| since < SPINNER_AFTER) {
        ui.ctx().request_repaint_after(SPINNER_AFTER);
    }
    let mut action = None;
    ui.vertical_centered(|ui| {
        ui.set_min_height(ui.available_height());
        ui.add_space(60.0);
        let line = |text: &str, color| RichText::new(text).size(14.0).color(color);
        if let Some(since) = waiting {
            if since >= SPINNER_AFTER {
                ui.spinner();
                ui.label(line(tr!(reading_folder), theme.text_dim));
            }
            return;
        }
        let text = match files.error() {
            None if files.filters.is_empty() && files.query.is_empty() => tr!(folder_empty),
            None => tr!(nothing_matches),
            Some(ListError::NotFound) => tr!(folder_gone),
            Some(ListError::Denied) => tr!(folder_denied),
            Some(ListError::NotAFolder) => tr!(not_a_folder),
            Some(ListError::Unavailable) => tr!(listing_unavailable),
            Some(ListError::System(message)) => message,
        };
        ui.label(line(text, theme.text));
        if files.error() == Some(&ListError::Denied) && cfg!(target_os = "macos") {
            ui.add_space(4.0);
            ui.label(line(tr!(folder_denied_hint), theme.text_dim));
            ui.add_space(8.0);
            let id = ui.scope_id().with("privacy_settings");
            let label = tr!(open_privacy_settings);
            if pill_button(ui, id, label, false, PillStyle::Primary, theme).clicked() {
                action = Some(FilesAction::OpenPrivacySettings);
            }
        }
    });
    Some(action)
}

fn total_text<'a>(rows: impl Iterator<Item = &'a BrowseRow>) -> (usize, String) {
    let mut count = 0;
    let mut bytes = 0;
    let mut complete = true;
    for row in rows {
        count += 1;
        bytes += row.bytes.unwrap_or(0);
        complete &= row.bytes.is_some() || row.entry.kind != EntryKind::Folder;
    }
    let text = format_bytes(bytes);
    let text = if complete {
        text
    } else if bytes == 0 {
        tr!(not_scanned).to_owned()
    } else {
        format!(tr!(at_least_fmt), bytes = text)
    };
    (count, text)
}

fn render_footer(
    ui: &mut Ui,
    files: &FilesState,
    view: &FilesView<'_>,
    theme: &Theme,
) -> Option<FilesAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        let (count, bytes) = total_text(files.selection());
        let has_selection = count > 0;
        let summary = if has_selection {
            format!(tr!(selected_total_fmt), count = count, bytes = bytes)
        } else {
            let (count, bytes) = total_text(files.shown());
            format!(tr!(items_total_fmt), count = count, bytes = bytes)
        };
        ui.label(RichText::new(summary).size(12.0).color(theme.text));
        ui.label(
            RichText::new(sizes_note(view))
                .size(11.5)
                .color(theme.text_faint),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let button = |ui: &mut Ui, label: &str, style| {
                let id = ui.scope_id().with(("files_footer", label));
                pill_button(ui, id, label, false, style, theme).clicked()
            };
            if has_selection {
                if button(ui, tr!(move_to_trash), PillStyle::Subtle) {
                    action = Some(FilesAction::Command(PathCommand::Trash));
                }
                if button(ui, tr!(stage_for_cleanup), PillStyle::Ghost) {
                    action = Some(FilesAction::Command(PathCommand::Stage));
                }
            } else if view.host.scan.running() {
                if button(ui, tr!(cancel_scan), PillStyle::Subtle) {
                    action = Some(FilesAction::CancelScan);
                }
                ui.spinner();
            } else if button(ui, tr!(scan_this_folder), PillStyle::Subtle) {
                action = Some(FilesAction::Scan(files.folder.clone()));
            }
        });
    });
    action
}

fn sizes_note(view: &FilesView<'_>) -> String {
    let scan = &view.host.scan;
    if scan.running() {
        return tr!(sizes_measuring).to_owned();
    }
    if let Some(saved) = scan.inspected_snapshot() {
        let when = date_text(saved.created_at_ms / 1000);
        return format!(tr!(sizes_from_snapshot_fmt), when = when);
    }
    if view.sizes.is_some() {
        tr!(sizes_from_scan).to_owned()
    } else {
        tr!(sizes_missing).to_owned()
    }
}

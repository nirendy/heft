use crate::browse::{BrowseColumn, BrowseState, parent_of};
use crate::dates::DateColumn;
use crate::state::{DiskViewMode, HostRuntimeState, LensDragPayload, PaneState};
use crate::views::lens_bar::{LensBar, LensBarAction, gather_choice};
use crate::views::path_menu::{PathCommand, PathMenu};
use crate::views::process_table::step_selection;
use chrono::{Datelike, Local, TimeZone};
use egui::{Event, FontId, Key, Modifiers, Rect, RichText, Ui, Vec2};
use heft_application::{BrowseItem, BrowseRow, RowSource};
use heft_core::Resource;
use heft_core::format::{collapse_home, expand_home, format_bytes};
use heft_core::listing::{EntryKind, ListError};
use heft_core::tree::{DiskTree, VirtualNodeKind};
use heft_lenses::{LensConfig, LensRoute};
use heft_ui::visualization::{TreeRenderer, TreeView, address_key};
use heft_ui::{
    Cell, Column, DataTable, IconKind, PillStyle, Theme, card, cr, icon_button, paint_icon,
    pill_button, tr, with_alpha,
};
use std::collections::BTreeSet;
use std::time::Duration;

const ROW_HEIGHT: f32 = 25.0;
const FOOTER_HEIGHT: f32 = 46.0;
const SIDEBAR_WIDTH: f32 = 196.0;
const ICON_WIDTH: f32 = 20.0;
const CHART_SHARE: f32 = 0.38;
const NARROWEST_CHART: f32 = 260.0;
const NARROWEST_NOTE: f32 = 90.0;
const WIDTH_TO_STAGE: f32 = 150.0;
const SPINNER_AFTER: Duration = Duration::from_millis(200);

pub enum BrowseAction {
    Command(PathCommand),
    Mark {
        dimension: String,
        mark: String,
        path: String,
    },
    LensBar(LensBarAction),
    OpenMenu {
        path: String,
        bytes: u64,
    },
    HideColumn {
        dimension: String,
        hidden: bool,
    },
    DateColumn(DateColumn, bool),
    ItemDates(heft_core::listing::Entry, RowSource),
    NewLens,
    Scan(String),
    ChooseScan,
    EditPlaces,
    ScanHistory,
    CancelScan,
    BackToLive,
    OpenPrivacySettings,
}

pub struct FolderPlace {
    pub path: String,
    pub label: String,
}

pub struct BrowseView<'a> {
    pub host: &'a HostRuntimeState,
    pub lenses: &'a LensConfig,
    pub sizes: Option<&'a DiskTree>,
    pub places: &'a [FolderPlace],
    pub show_volumes: bool,
    pub date_columns: &'a BTreeSet<DateColumn>,
    pub view_name: &'a mut String,
    pub version_rule: Option<&'a str>,
    pub is_local: bool,
    pub listens: bool,
}

struct Navigator<'a> {
    browse: &'a mut BrowseState,
    route: &'a mut LensRoute,
}

impl Navigator<'_> {
    fn open_folder(&mut self, folder: &str) {
        self.browse.open_folder(self.route, folder);
    }

    fn open_row(&mut self, row: &BrowseRow) -> Option<BrowseAction> {
        match row {
            BrowseRow::Group(group) => self.browse.open_group(self.route, group),
            BrowseRow::Item(item) if item.entry.leads_to_folder() && !item.entry.is_app() => {
                self.open_folder(&item.entry.path);
            }
            BrowseRow::Item(item) => {
                let path = item.entry.path.clone();
                return Some(BrowseAction::Command(PathCommand::Open(path)));
            }
        }
        None
    }
}

pub fn render_browse(
    ui: &mut Ui,
    browse: &mut BrowseState,
    pane: &mut PaneState,
    mut view: BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    if let (BrowseColumn::Date(date), _) = browse.sort
        && !view.date_columns.contains(&date)
    {
        browse.sort_by(BrowseColumn::Size);
    }
    let mut route = std::mem::take(&mut pane.route);
    let mut at = Navigator {
        browse,
        route: &mut route,
    };
    let mut action = if view.listens {
        handle_keys(ui, &mut at)
    } else {
        None
    };
    if std::mem::take(&mut pane.focus_search_requested) {
        ui.memory_mut(|memory| memory.request_focus(filter_id()));
    }
    action = render_toolbar(ui, &mut at, pane, &view, theme).or(action);
    ui.add_space(4.0);
    action = render_lens_bar(ui, &mut at, pane, &mut view, theme).or(action);
    action = scan_controls(ui, at.browse, view.host.scan.running(), view.is_local).or(action);
    action = file_controls(ui, at.browse).or(action);
    action = render_notices(ui, &at, &view, theme).or(action);
    ui.add_space(6.0);
    egui::Panel::left("browse_sidebar")
        .resizable(false)
        .exact_size(SIDEBAR_WIDTH)
        .frame(egui::Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if render_places(ui, &mut at, &view, theme) {
                        action = Some(BrowseAction::EditPlaces);
                    }
                    ui.add_space(10.0);
                    action = render_facets(ui, &mut at, &view, theme).or(action.take());
                });
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            left: 10,
            ..Default::default()
        }))
        .show(ui, |ui| {
            let has_chart = pane.disk_view_mode != DiskViewMode::List;
            let has_list = !has_chart || pane.list_beside_chart;
            if has_chart && has_list {
                let width = (ui.available_width() * CHART_SHARE).max(NARROWEST_CHART);
                egui::Panel::right("browse_chart")
                    .resizable(true)
                    .default_size(width)
                    .min_size(NARROWEST_CHART)
                    .frame(egui::Frame::NONE)
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        action = render_chart(ui, &mut at, pane, &view, theme).or(action.take());
                    });
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    action = if has_list {
                        render_table(ui, &mut at, &view, theme)
                    } else {
                        render_chart(ui, &mut at, pane, &view, theme)
                    }
                    .or(action.take());
                });
        });
    if route != pane.route {
        pane.route = route;
    }
    action
}

fn filter_id() -> egui::Id {
    egui::Id::unique("browse_filter")
}

fn handle_keys(ui: &mut Ui, at: &mut Navigator<'_>) -> Option<BrowseAction> {
    if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L)) {
        at.browse.address = Some(at.browse.folder.clone());
    }
    if ui.ctx().egui_wants_keyboard_input() {
        return None;
    }
    let browse = &mut *at.browse;
    let cursor = browse.cursor.as_deref().and_then(|p| browse.position(p));
    let pressed = |modifiers: Modifiers, key: Key| ui.input_mut(|i| i.consume_key(modifiers, key));
    if !egui::Popup::is_any_open(ui.ctx()) && pressed(Modifiers::NONE, Key::Escape) {
        browse.clear_selection();
    } else if pressed(Modifiers::COMMAND, Key::ArrowUp) || pressed(Modifiers::NONE, Key::ArrowLeft)
    {
        browse.go_up(at.route);
    } else if pressed(Modifiers::COMMAND, Key::Backspace) {
        if browse.selection().any(|row| row.item().is_some()) {
            return Some(BrowseAction::Command(PathCommand::Trash));
        }
    } else if browse.source() == RowSource::Live
        && pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::N)
    {
        return Some(BrowseAction::Command(PathCommand::NewFolder));
    } else if browse.source() == RowSource::Live && pressed(Modifiers::NONE, Key::F2) {
        let selected = browse.selection().filter(|row| row.item().is_some());
        if selected.count() == 1 {
            return Some(BrowseAction::Command(PathCommand::Rename));
        }
    } else if pressed(Modifiers::NONE, Key::Backspace) {
        browse.go_up(at.route);
    } else if pressed(Modifiers::COMMAND, Key::A) {
        browse.select_all();
    } else if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Period) {
        browse.show_hidden = !browse.show_hidden;
        browse.arrange();
    } else if pressed(Modifiers::NONE, Key::Slash) {
        ui.memory_mut(|memory| memory.request_focus(filter_id()));
    } else if pressed(Modifiers::NONE, Key::OpenBracket) {
        browse.go_back(at.route);
    } else if pressed(Modifiers::NONE, Key::CloseBracket) {
        browse.go_forward(at.route);
    } else if pressed(Modifiers::COMMAND, Key::ArrowDown)
        || pressed(Modifiers::NONE, Key::ArrowRight)
        || pressed(Modifiers::NONE, Key::Enter)
    {
        if let Some(row) = cursor.map(|index| browse.row(index).clone()) {
            return at.open_row(&row);
        }
    } else if let Some(next) = step_selection(ui, cursor, browse.len()) {
        if ui.input(|i| i.modifiers.shift) {
            browse.extend_to(next);
        } else {
            let key = browse.row(next).key().to_owned();
            browse.select_only(&key);
        }
    }
    let copies = ui.input(|i| i.events.iter().any(|event| matches!(event, Event::Copy)));
    let paths: Vec<_> = at.browse.selection().filter_map(path_of).collect();
    if copies && !paths.is_empty() {
        ui.ctx().copy_text(paths.join("\n"));
    }
    None
}

fn path_of(row: &BrowseRow) -> Option<&str> {
    row.item().map(|item| item.entry.path.as_str())
}

fn render_toolbar(
    ui: &mut Ui,
    at: &mut Navigator<'_>,
    pane: &mut PaneState,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        let arrow = |ui: &mut Ui, enabled: bool, sign: &str, hint: &str| {
            ui.add_enabled(enabled, egui::Button::new(sign))
                .on_hover_text(hint)
                .clicked()
        };
        if arrow(ui, at.browse.can_go_back(), "◀", tr!(previous_folder)) {
            at.browse.go_back(at.route);
        }
        if arrow(ui, at.browse.can_go_forward(), "▶", tr!(next_folder)) {
            at.browse.go_forward(at.route);
        }
        let has_parent =
            parent_of(&at.browse.folder).is_some() || at.browse.opened_here(at.route).is_some();
        if arrow(ui, has_parent, "▲", tr!(up_folder)) {
            at.browse.go_up(at.route);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            action = render_column_choice(ui, at.browse, view);
            let filter = ui.add(
                egui::TextEdit::singleline(&mut at.browse.query)
                    .id(filter_id())
                    .hint_text(tr!(filter_folder))
                    .desired_width(140.0),
            );
            if filter.changed() {
                at.browse.arrange();
            }
            if pane.disk_view_mode != DiskViewMode::List {
                ui.toggle_value(&mut pane.list_beside_chart, tr!(list))
                    .on_hover_text(tr!(list_beside_chart));
                ui.label(RichText::new("+").color(theme.text_faint));
            }
            for mode in DiskViewMode::ALL.into_iter().rev() {
                let id = ui.scope_id().with(("disk_mode", mode.label()));
                let is_active = pane.disk_view_mode == mode;
                if pill_button(ui, id, mode.label(), is_active, PillStyle::Subtle, theme).clicked()
                {
                    pane.disk_view_mode = mode;
                }
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                render_address(ui, at, view, theme);
            });
        });
    });
    action
}

fn render_column_choice(
    ui: &mut Ui,
    browse: &mut BrowseState,
    view: &BrowseView<'_>,
) -> Option<BrowseAction> {
    let mut action = None;
    ui.menu_button(tr!(lens_columns), |ui| {
        ui.set_max_width(315.0);
        for date in DateColumn::ALL {
            let mut shown = view.date_columns.contains(&date);
            if ui
                .checkbox(&mut shown, date.title())
                .on_hover_text(date.help())
                .changed()
            {
                action = Some(BrowseAction::DateColumn(date, shown));
            }
        }
        ui.add(egui::Label::new(tr!(folder_dates)).wrap());
        ui.add(egui::Label::new(tr!(date_warning)).wrap());
        ui.separator();
        for dim in view.lenses.dimensions_for(Resource::Disk) {
            let mut shown = browse.lens_columns().contains(&dim.dimension);
            if ui.checkbox(&mut shown, &dim.dimension).changed() {
                action = Some(BrowseAction::HideColumn {
                    dimension: dim.dimension.clone(),
                    hidden: !shown,
                });
            }
        }
        if ui.button(tr!(new_lens)).clicked() {
            action = Some(BrowseAction::NewLens);
            ui.close();
        }
        ui.separator();
        let dotfiles = ui.checkbox(&mut browse.show_hidden, tr!(show_dotfiles));
        if dotfiles.changed() {
            browse.arrange();
        }
    });
    action
}

fn render_lens_bar(
    ui: &mut Ui,
    at: &mut Navigator<'_>,
    pane: &PaneState,
    view: &mut BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let bar = LensBar {
        lenses: view.lenses,
        resource: Resource::Disk,
        resource_name: tr!(disk),
        saved_view: pane.active_saved_view.as_deref(),
        view_name: view.view_name,
    };
    let is_narrowed = !at.route.filters.is_empty() && at.route.next_groups().next().is_none();
    let folder = &at.browse.folder;
    let covered = view
        .sizes
        .is_some_and(|tree| tree.find_by_path(folder).is_some());
    let reviewable =
        view.version_rule == Some(folder.as_str()) && at.browse.source() == RowSource::Live;
    let mut review = false;
    let gather = &mut at.browse.gather;
    *gather &= covered && is_narrowed;
    let action = bar.show(ui, at.route, theme, |ui| {
        if reviewable {
            review = ui.button(tr!(review_saved_versions)).clicked();
        }
        if is_narrowed {
            gather_choice(ui, gather, covered, theme);
        }
    });
    if review {
        Some(BrowseAction::Command(PathCommand::ReviewVersions(
            folder.clone(),
        )))
    } else {
        action.map(BrowseAction::LensBar)
    }
}

pub(super) fn scan_controls(
    ui: &mut Ui,
    browse: &mut BrowseState,
    running: bool,
    local: bool,
) -> Option<BrowseAction> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        if running {
            ui.spinner();
            if ui.button(tr!(cancel_scan)).clicked() {
                action = Some(BrowseAction::CancelScan);
            }
        } else {
            if ui
                .button(tr!(scan_this_folder))
                .on_hover_text(&browse.folder)
                .clicked()
            {
                action = Some(BrowseAction::Scan(browse.folder.clone()));
            }
            if ui.button(tr!(fresh_disk)).clicked() {
                action = Some(BrowseAction::Scan("/".into()));
            }
            if ui.button(tr!(choose_scan)).clicked() {
                action = Some(BrowseAction::ChooseScan);
            }
        }
        if ui.button(tr!(scan_history)).clicked() {
            action = Some(BrowseAction::ScanHistory);
        }
        ui.menu_button(tr!(size_help), |ui| {
            ui.set_width(335.0);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            ui.label(tr!(scan_accounting));
            ui.label(tr!(path_allocation));
            ui.label(tr!(allocation_caution));
        });
        if local {
            let status = match browse.folder_access() {
                Some(true) => tr!(access_readable),
                Some(false) => tr!(access_denied),
                None => tr!(access_unknown),
            };
            ui.menu_button(format!("{} · {status}", tr!(disk_access)), |ui| {
                ui.set_width(340.0);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                ui.strong(status);
                ui.monospace(&browse.folder);
                ui.label(tr!(access_evidence));
                if cfg!(target_os = "macos") {
                    ui.separator();
                    ui.label(tr!(access_fda));
                    ui.label(tr!(access_steps));
                    if let Ok(exe) = std::env::current_exe() {
                        ui.monospace(exe.display().to_string());
                    }
                    if ui.button(tr!(open_privacy_settings)).clicked() {
                        action = Some(BrowseAction::OpenPrivacySettings);
                        ui.close();
                    }
                }
            });
        }
        if browse.selected.len() == 1
            && let Some(item) = browse.selection().next().and_then(BrowseRow::item)
            && ui.button(tr!(item_dates)).clicked()
        {
            action = Some(BrowseAction::ItemDates(item.entry.clone(), browse.source()));
        }
        if !browse.selected.is_empty() && ui.button(tr!(clear_selection)).clicked() {
            browse.clear_selection();
        }
    });
    action
}

pub(super) fn file_controls(ui: &mut Ui, browse: &BrowseState) -> Option<BrowseAction> {
    let mut action = None;
    let is_live = browse.source() == RowSource::Live && browse.error().is_none();
    let selected = browse.selection().filter(|row| row.item().is_some());
    let count = selected.count();
    ui.horizontal(|ui| {
        for (applies, label, command) in [
            (true, tr!(new_folder), PathCommand::NewFolder),
            (count == 1, tr!(rename_item), PathCommand::Rename),
            (count > 0, tr!(copy_to), PathCommand::CopyTo),
            (count > 0, tr!(move_to), PathCommand::MoveTo),
        ] {
            let button = ui.add_enabled(is_live && applies, egui::Button::new(label));
            if button.clicked() {
                action = Some(BrowseAction::Command(command));
            }
        }
    });
    action
}

fn render_notices(
    ui: &mut Ui,
    at: &Navigator<'_>,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let wants_groups = at.route.next_groups().next().is_some();
    let answered = at.browse.waiting_for().is_none();
    if at.browse.gather
        && let Some(bytes) = at.browse.matched_bytes
    {
        ui.small(format!(tr!(matched_allocation), format_bytes(bytes)));
    }
    let source = at.browse.source();
    let (text, color) = if let Some(error) = &view.host.last_error {
        (error.clone(), theme.danger)
    } else if let Some(saved) = view.host.viewed_snapshot() {
        let when = date_text(saved.created_at_ms / 1000);
        (format!(tr!(saved_scan_fmt), when = when), theme.warn)
    } else if answered && source == RowSource::LastScan {
        (tr!(sizes_from_last_scan).to_owned(), theme.warn)
    } else if view.host.scan.is_outdated(&at.browse.folder) {
        (tr!(sizes_outdated).to_owned(), theme.warn)
    } else if answered && wants_groups && source != RowSource::Groups {
        (tr!(scan_to_group).to_owned(), theme.accent)
    } else {
        return None;
    };
    let mut action = None;
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(with_alpha(color, 0.13))
        .corner_radius(cr(6.0))
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(text).size(12.0).color(theme.text));
                if view.host.scan.running() {
                    return;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let id = ui.scope_id().with("notice_scan");
                    let is_past = view.host.viewed_snapshot().is_some();
                    let (label, next) = if is_past {
                        (tr!(return_to_live), BrowseAction::BackToLive)
                    } else {
                        let folder = at.browse.folder.clone();
                        (tr!(scan_this_folder), BrowseAction::Scan(folder))
                    };
                    if pill_button(ui, id, label, false, PillStyle::Subtle, theme).clicked() {
                        action = Some(next);
                    }
                });
            });
        });
    action
}

fn render_address(ui: &mut Ui, at: &mut Navigator<'_>, view: &BrowseView<'_>, theme: &Theme) {
    if let Some(mut address) = at.browse.address.take() {
        let field = ui.add(
            egui::TextEdit::singleline(&mut address)
                .id_salt("browse_address")
                .hint_text(tr!(path_to_open))
                .desired_width(f32::INFINITY),
        );
        if !field.has_focus() && !field.lost_focus() {
            field.request_focus();
        }
        if !field.lost_focus() {
            at.browse.address = Some(address);
        } else if ui.input(|i| i.key_pressed(Key::Enter)) && !address.trim().is_empty() {
            at.open_folder(&expand_home(address.trim(), &view.lenses.home));
        }
        return;
    }
    let home = view.lenses.home.as_str();
    let mut crumbs: Vec<(String, String)> = Vec::new();
    let mut path = at.browse.folder.as_str();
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
        .id_salt("browse_crumbs")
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
        at.browse.address = Some(at.browse.folder.clone());
    }
    if let Some(folder) = target {
        at.open_folder(&folder);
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

fn render_places(
    ui: &mut Ui,
    at: &mut Navigator<'_>,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> bool {
    let edit = ui
        .horizontal(|ui| {
            heading(ui, tr!(places), theme);
            ui.small_button(tr!(edit_places)).clicked()
        })
        .inner;
    let sample = view.host.telemetry_history.latest();
    let volumes = sample
        .filter(|_| view.show_volumes)
        .map_or(&[][..], |sample| sample.volumes.as_slice());
    let mounts = volumes.iter().map(|volume| {
        let mount = volume.mount_point.as_str();
        let folder = mount.rsplit('/').next().filter(|name| !name.is_empty());
        let free = format_bytes(volume.available_bytes);
        (
            mount,
            folder.unwrap_or(if volume.name.contains('/') {
                mount
            } else {
                &volume.name
            }),
            IconKind::Disk,
            format!(tr!(free_space_fmt), bytes = free),
        )
    });
    let folders = view.places.iter().map(|place| {
        let icon = if place.path == view.lenses.home {
            IconKind::HostLocal
        } else {
            IconKind::Folder
        };
        (
            place.path.as_str(),
            place.label.as_str(),
            icon,
            if at.browse.folder == place.path
                && matches!(
                    at.browse.error(),
                    Some(ListError::NotFound | ListError::NotAFolder)
                )
            {
                tr!(place_missing).to_owned()
            } else {
                String::new()
            },
        )
    });
    let mut target = None;
    for (path, label, icon, detail) in folders.chain(mounts) {
        let row = SideRow {
            label,
            detail: &detail,
            active: at.browse.folder == *path,
            indent: 0.0,
        };
        let clicked = side_row(ui, &row, theme, |ui, rect| {
            paint_icon(ui.painter(), rect, icon, theme.text_dim, 1.3);
        })
        .on_hover_text(path)
        .clicked();
        if clicked {
            target = Some(path.to_owned());
        }
    }
    if let Some(path) = target {
        at.open_folder(&path);
    }
    edit
}

fn render_facets(
    ui: &mut Ui,
    at: &mut Navigator<'_>,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    heading(ui, tr!(lens_filters), theme).on_hover_text(tr!(lens_filters_hint));
    let audit = view.host.scan.audit();
    let mut action = None;
    let dragged = egui::DragAndDrop::has_payload_of_type::<LensDragPayload>(ui.ctx());
    for (index, dim) in view.lenses.dimensions_for(Resource::Disk).enumerate() {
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
                    let filter = at.route.filters.get(name);
                    let row = SideRow {
                        label: mark.unwrap_or(tr!(unmarked)),
                        detail,
                        active: filter.is_some_and(|current| current.as_deref() == *mark),
                        indent: 6.0,
                    };
                    let color = mark.map_or(theme.text_faint, |mark| theme.key_color(mark, 0));
                    let response = side_row(ui, &row, theme, |ui, rect| {
                        ui.painter().circle_filled(rect.center(), 3.6, color);
                    });
                    if response.clicked() {
                        at.route.toggle(name, *mark);
                    }
                    let Some(mark) = mark.filter(|_| dragged && dim.derive.is_none()) else {
                        continue;
                    };
                    if response.dnd_hover_payload::<LensDragPayload>().is_some() {
                        let edge = egui::Stroke::new(1.5_f32, theme.accent);
                        let inside = egui::StrokeKind::Inside;
                        ui.painter()
                            .rect_stroke(response.rect, cr(6.0), edge, inside);
                    }
                    if let Some(item) = response.dnd_release_payload::<LensDragPayload>() {
                        action = Some(BrowseAction::Mark {
                            dimension: name.clone(),
                            mark: mark.to_owned(),
                            path: item.path.clone(),
                        });
                    }
                }
            });
    }
    action
}

fn render_chart(
    ui: &mut Ui,
    at: &mut Navigator<'_>,
    pane: &mut PaneState,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let (chart, version) = at.browse.chart();
    let chart = chart.clone();
    let mut action = None;
    let folder = at.browse.folder.clone();
    let covered = view
        .sizes
        .is_some_and(|tree| tree.find_by_path(&folder).is_some());
    if !covered || chart.children_of(chart.root).is_empty() {
        card(ui, theme, |ui| {
            ui.set_min_size(ui.available_size());
            let is_ready = at.browse.waiting_for().is_none() && at.browse.error().is_none();
            if covered || !is_ready || view.host.scan.running() {
                action =
                    render_status(ui, at.browse, at.route, true, view.is_local, theme).flatten();
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(60.0);
                    let text = RichText::new(tr!(sizes_missing)).size(14.0);
                    ui.label(text.color(theme.text));
                    ui.add_space(8.0);
                    let id = ui.scope_id().with("chart_scan");
                    let label = tr!(scan_this_folder);
                    if pill_button(ui, id, label, false, PillStyle::Primary, theme).clicked() {
                        action = Some(BrowseAction::Scan(folder));
                    }
                });
            }
        });
        return action;
    }
    let volume = view
        .host
        .telemetry_history
        .latest()
        .and_then(|sample| sample.volume_for_path(&at.browse.folder))
        .filter(|volume| volume.mount_point == at.browse.folder && at.route.is_empty());
    let picture = TreeView {
        vtree: &chart,
        tree_version: version,
        focus_vid: chart.root,
        selected_vid: at
            .browse
            .cursor
            .as_deref()
            .and_then(|key| chart.find_by_address(key)),
        free_bytes: volume.map_or(0, |volume| volume.available_bytes),
        is_scanning: view.host.scan.running(),
        takes_keys: false,
    };
    let mut hovered = at.browse.hovered.take();
    let renderer = match pane.disk_view_mode {
        DiskViewMode::Treemap => {
            TreeRenderer::Treemap(&mut pane.treemap_anim, &mut pane.treemap_focus_idx)
        }
        _ => TreeRenderer::Sunburst(&mut pane.sunburst_anim, &mut hovered),
    };
    let touched = picture.show(ui, renderer, theme);
    if touched.go_up {
        at.browse.go_up(at.route);
    } else if let Some(id) = touched.clicked_vid {
        at.browse.open_in_chart(at.route, id);
    }
    if let Some(node) = touched.menu_vid.and_then(|id| chart.get(id))
        && let VirtualNodeKind::Directory { path } | VirtualNodeKind::File { path } = &node.kind
    {
        action = Some(BrowseAction::OpenMenu {
            path: path.clone(),
            bytes: node.size,
        });
    }
    action
}

pub(super) fn columns<'a>(
    lens_columns: &'a [String],
    dates: &BTreeSet<DateColumn>,
) -> Vec<Column<'a, BrowseColumn>> {
    let column = |id, title, width| Column {
        id,
        title,
        width,
        grows: false,
        right_aligned: false,
        editable: false,
    };
    let mut columns = vec![
        Column {
            grows: true,
            ..column(BrowseColumn::Name, tr!(name), 170.0)
        },
        Column {
            right_aligned: true,
            ..column(BrowseColumn::Size, tr!(size), 104.0)
        },
    ];
    columns.extend(
        dates
            .iter()
            .map(|&date| column(BrowseColumn::Date(date), date.title(), 145.0)),
    );
    columns.extend(lens_columns.iter().enumerate().map(|(index, name)| Column {
        editable: true,
        ..column(BrowseColumn::Lens(index), name.as_str(), 122.0)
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

fn paint_name(cell: &Cell<'_>, row: &BrowseRow, browse: &BrowseState, theme: &Theme) {
    let words = FontId::proportional(13.0);
    let middle = egui::pos2(cell.rect.left() + 7.0, cell.rect.center().y);
    let left = cell.rect.left() + ICON_WIDTH;
    let item = match row {
        BrowseRow::Item(item) => item,
        BrowseRow::Group(group) => {
            let color = group
                .mark
                .as_deref()
                .map_or(theme.text_faint, |mark| theme.key_color(mark, 0));
            cell.painter.circle_filled(middle, 5.0, color);
            let name = group.mark.as_deref().unwrap_or(tr!(unmarked));
            let files = format!(tr!(group_files_fmt), count = group.files);
            cell.text_from(left, &format!("{name} · {files}"), words, theme.text);
            return;
        }
    };
    let entry = &item.entry;
    if entry.leads_to_folder() {
        let icon = Rect::from_center_size(middle, Vec2::splat(14.0));
        paint_icon(cell.painter, icon, IconKind::Folder, theme.accent, 1.4);
    } else {
        cell.painter.rect_stroke(
            Rect::from_center_size(middle, Vec2::new(8.5, 11.0)),
            cr(1.5),
            egui::Stroke::new(1.2_f32, theme.text_faint),
            egui::StrokeKind::Inside,
        );
    }
    let below = entry.path.strip_prefix(&browse.folder);
    let place = below.filter(|_| browse.gather);
    let name = place.map_or(entry.name.as_str(), |path| path.trim_start_matches('/'));
    if matches!(entry.kind, EntryKind::Link { .. }) {
        cell.text_from(left, &format!("{name}  ↗"), words, theme.text_dim);
    } else {
        let color = if entry.is_hidden() {
            theme.text_dim
        } else {
            theme.text
        };
        cell.text_from(left, name, words, color);
    }
}

fn is_folder(item: &BrowseItem) -> bool {
    item.entry.kind == EntryKind::Folder
}

fn paint_cell(
    cell: &Cell<'_>,
    column: BrowseColumn,
    row: &BrowseRow,
    largest: u64,
    browse: &BrowseState,
    theme: &Theme,
) {
    match column {
        BrowseColumn::Name => paint_name(cell, row, browse, theme),
        BrowseColumn::Size => {
            let Some(bytes) = row.bytes() else {
                if row.item().is_some_and(is_folder) {
                    let small = FontId::proportional(11.0);
                    cell.text(tr!(not_scanned), small, theme.text_faint);
                }
                return;
            };
            let share = bytes as f32 / largest.max(1) as f32;
            let left = cell.rect.right() - cell.rect.width() * share;
            let bar = Rect::from_min_max(
                egui::pos2(left, cell.rect.top() + 4.0),
                egui::pos2(cell.rect.right() + 4.0, cell.rect.bottom() - 4.0),
            );
            let fill = with_alpha(theme.accent, 0.20);
            cell.painter.rect_filled(bar, cr(3.0), fill);
            cell.text(&format_bytes(bytes), FontId::monospace(11.5), theme.text);
        }
        BrowseColumn::Date(date) => {
            let text = crate::dates::date_text(date.seconds(row), false);
            cell.text(&text, FontId::proportional(12.0), theme.text_dim);
        }
        BrowseColumn::Lens(index) => {
            let dimension = browse.lens_columns().get(index);
            if let Some(mark) = dimension.and_then(|name| row.mark(name)) {
                cell.mark(mark, FontId::proportional(12.0), theme);
            }
        }
    }
}

fn render_table(
    ui: &mut Ui,
    at: &mut Navigator<'_>,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let mut action = None;
    card(ui, theme, |ui| {
        if let Some(chosen) = render_status(ui, at.browse, at.route, false, view.is_local, theme) {
            action = chosen;
            return;
        }
        let browse = &mut *at.browse;
        let largest = browse.shown().filter_map(BrowseRow::bytes).max();
        let chosen: Vec<String> = browse
            .selection()
            .filter_map(path_of)
            .map(str::to_owned)
            .collect();
        let affected = |path: &str| {
            if chosen.iter().any(|chosen| chosen == path) {
                chosen.clone()
            } else {
                vec![path.to_owned()]
            }
        };
        let cursor = browse.cursor.as_deref().and_then(|p| browse.position(p));
        let scroll = std::mem::take(&mut browse.scroll_to_cursor);
        let size = Vec2::new(
            ui.available_width(),
            (ui.available_height() - FOOTER_HEIGHT).max(ROW_HEIGHT * 4.0),
        );
        let mut command = None;
        let table = DataTable {
            columns: &columns(browse.lens_columns(), view.date_columns),
            sorted_by: Some(browse.sort),
            row_count: browse.len(),
            row_height: ROW_HEIGHT,
            is_selected: &|row| browse.selected.contains(browse.row(row).key()),
            scroll_to: cursor.filter(|_| scroll),
        };
        let paint = |row: usize, column, cell: Cell<'_>| {
            let row = browse.row(row);
            paint_cell(&cell, column, row, largest.unwrap_or(1), browse, theme);
        };
        let menu = |row: usize, ui: &mut Ui| {
            let Some(item) = browse.row(row).item() else {
                return;
            };
            let menu = PathMenu {
                paths: &affected(&item.entry.path),
                marks: &item.marks,
                lenses: view.lenses,
                is_local: view.is_local,
                is_app: item.entry.is_app(),
                is_folder: item.entry.leads_to_folder(),
                live_directory: browse.source() == RowSource::Live
                    && item.entry.kind == EntryKind::Folder
                    && !item.entry.is_app(),
                in_browse: true,
                can_change: browse.source() == RowSource::Live,
            };
            if let Some(picked) = menu.show(ui) {
                command = Some(picked);
            }
        };
        let output = ui
            .allocate_ui(size, |ui| table.show(ui, theme, paint, menu))
            .inner;

        let edited = output.edited_cell.and_then(|(row, column)| {
            let BrowseColumn::Lens(index) = column else {
                return None;
            };
            Some(PathCommand::EditMark {
                dimension: browse.lens_columns().get(index)?.clone(),
                paths: affected(path_of(browse.row(row))?),
            })
        });
        let edits = edited.is_some();
        command = command.or(edited);
        if let Some(row) = output.hovered_row {
            browse.hovered = Some(address_key(browse.row(row).key()));
        }
        if let Some(item) = output.dragged_row.and_then(|row| browse.row(row).item()) {
            let payload = LensDragPayload {
                path: item.entry.path.clone(),
                collapsed_path: collapse_home(&item.entry.path, &view.lenses.home),
                label: item.entry.name.clone(),
                bytes: item.bytes.unwrap_or(0),
                source_dimension: None,
            };
            egui::DragAndDrop::set_payload(ui.ctx(), payload);
        }
        if let Some(column) = output.clicked_header {
            browse.sort_by(column);
        }
        if output.hovered
            && output.hovered_row.is_none()
            && output.clicked_row.is_none()
            && ui.input(|i| i.pointer.primary_clicked())
        {
            browse.clear_selection();
        }
        if let Some((row, _)) = output.clicked_row {
            let key = browse.row(row).key().to_owned();
            let (modifiers, secondary) =
                ui.input(|i| (i.modifiers, i.pointer.secondary_released()));
            if (secondary || edits) && browse.selected.contains(&key) {
                browse.cursor = Some(key);
            } else if modifiers.command {
                browse.toggle_selected(&key);
            } else if modifiers.shift {
                browse.extend_to(row);
            } else {
                browse.select_only(&key);
            }
        }
        if let Some(row) = output.double_clicked_row {
            let row = browse.row(row).clone();
            action = at.open_row(&row);
        }
        match command {
            Some(PathCommand::Open(path)) => {
                let row = at.browse.position(&path);
                let row = row.map(|row| at.browse.row(row).clone());
                action = row.and_then(|row| at.open_row(&row));
            }
            Some(PathCommand::ShowOnly { dimension, mark }) => {
                at.route.narrow(&dimension, Some(&mark));
            }
            Some(PathCommand::ShowContents(folder)) => at.open_folder(&folder),
            Some(command) => action = Some(BrowseAction::Command(command)),
            None => {}
        }
        ui.add_space(6.0);
        if let Some(chosen) = render_footer(ui, at.browse, view, theme) {
            action = Some(chosen);
        }
    });
    action
}

fn render_status(
    ui: &mut Ui,
    browse: &BrowseState,
    route: &LensRoute,
    for_chart: bool,
    local: bool,
    theme: &Theme,
) -> Option<Option<BrowseAction>> {
    if browse.len() > 0 && !for_chart {
        return None;
    }
    let waiting = browse.waiting_for();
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
        let text = match browse.error() {
            None if for_chart && browse.len() > 0 => tr!(nothing_to_draw),
            None if route.filters.is_empty() && browse.query.is_empty() => tr!(folder_empty),
            None => tr!(nothing_matches),
            Some(error) => list_error(error),
        };
        ui.label(line(text, theme.text));
        if browse.error() == Some(&ListError::Denied)
            && local
            && cfg!(target_os = "macos")
            && !for_chart
        {
            ui.add_space(4.0);
            ui.label(line(tr!(folder_denied_hint), theme.text_dim));
            ui.add_space(8.0);
            let id = ui.scope_id().with("privacy_settings");
            let label = tr!(open_privacy_settings);
            if pill_button(ui, id, label, false, PillStyle::Primary, theme).clicked() {
                action = Some(BrowseAction::OpenPrivacySettings);
            }
        }
    });
    Some(action)
}

pub(crate) fn list_error(error: &ListError) -> &str {
    match error {
        ListError::NotFound => tr!(folder_gone),
        ListError::Denied => tr!(folder_denied),
        ListError::NotAFolder => tr!(not_a_folder),
        ListError::Unavailable => tr!(listing_unavailable),
        ListError::System(message) => message,
    }
}

fn total_text<'a>(rows: impl Iterator<Item = &'a BrowseRow>) -> (usize, String) {
    let mut count = 0;
    let mut bytes = 0;
    let mut complete = true;
    for row in rows {
        count += 1;
        bytes += row.bytes().unwrap_or(0);
        complete &= row.bytes().is_some() || !row.item().is_some_and(is_folder);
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
    browse: &BrowseState,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        let (count, bytes) = total_text(browse.selection());
        let summary = if count > 0 {
            format!(tr!(selected_total_fmt), count = count, bytes = bytes)
        } else {
            let (count, bytes) = total_text(browse.shown());
            format!(tr!(items_total_fmt), count = count, bytes = bytes)
        };
        ui.label(RichText::new(summary).size(12.0).color(theme.text));
        let can_remove = view.is_local && browse.selection().any(|row| row.item().is_some());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let button = |ui: &mut Ui, label: &str, style| {
                let id = ui.scope_id().with(("browse_footer", label));
                pill_button(ui, id, label, false, style, theme).clicked()
            };
            if can_remove && !view.host.scan.running() {
                if button(ui, tr!(move_to_trash), PillStyle::Subtle) {
                    action = Some(BrowseAction::Command(PathCommand::Trash));
                }
                if ui.available_width() > WIDTH_TO_STAGE
                    && button(ui, tr!(stage_for_cleanup), PillStyle::Ghost)
                {
                    action = Some(BrowseAction::Command(PathCommand::Stage));
                }
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if ui.available_width() > NARROWEST_NOTE {
                    let note = RichText::new(sizes_note(view)).size(11.5);
                    ui.add(egui::Label::new(note.color(theme.text_faint)).truncate());
                }
            });
        });
    });
    action
}

fn sizes_note(view: &BrowseView<'_>) -> String {
    let scan = &view.host.scan;
    if scan.running() {
        let (files, bytes, _) = scan.progress();
        let bytes = format_bytes(bytes);
        return format!(tr!(scanning_progress_fmt), files = files, bytes = bytes);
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

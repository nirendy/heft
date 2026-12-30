use crate::browse::{BrowseColumn, BrowseState, parent_of};
use crate::state::{HostRuntimeState, LensDragPayload, PaneState, ViewPanel};
use crate::views::lens_bar::{LensBar, LensBarAction, LensChoice, LensPicker, gather_choice};
use crate::views::path_menu::{PathCommand, PathMenu, Removal};
use crate::views::process_table::step_selection;
use chrono::{Datelike, Local, TimeZone};
use egui::containers::menu::MenuButton;
use egui::{Color32, Event, FontId, Key, Modifiers, Rect, RichText, Ui, Vec2};
use heft_application::{BrowseItem, BrowseRow, Change, RowSource};
use heft_core::Resource;
use heft_core::format::{collapse_home, expand_home, format_bytes, format_bytes_signed};
use heft_core::listing::{Entry, EntryKind, ListError};
use heft_core::tree::{DiskTree, VirtualNodeKind};
use heft_lenses::{LensConfig, LensRoute};
use heft_ui::visualization::{TreeRenderer, TreeView, Unused, address_key};
use heft_ui::{
    Cell, Column, DataTable, IconKind, PillStyle, Theme, button_info, card, cr, icon_button,
    notice, paint_icon, paint_triangle, pill_button, selectable_row, stays_open, tr, with_alpha,
    with_shortcut,
};
use std::time::Duration;

const ROW_HEIGHT: f32 = 25.0;
const FOOTER_HEIGHT: f32 = 32.0;
const MENU_WIDTH: f32 = 240.;
const INDENT: f32 = 14.;
const ICON_WIDTH: f32 = 20.0;
const ONE_ROW_TOOLBAR: f32 = 680.;
const WIDTH_TO_STAGE: f32 = 150.0;
const NARROWEST_NAME: f32 = 90.0;
const SPINNER_AFTER: Duration = Duration::from_millis(200);

pub enum BrowseAction {
    LoadFavoriteSizes,
    ToggleFavorite(String),
    ShowFreeSpace(bool),
    Command(PathCommand),
    LensBar(LensBarAction),
    OpenMenu(ChartItem),
    HideColumn { dimension: String, hidden: bool },
    NewLens,
    Scan(String),
    CancelScan,
    OpenPrivacySettings,
}

pub struct ChartItem {
    pub address: String,
    pub path: String,
    pub bytes: u64,
    pub is_folder: bool,
}

pub struct BrowseView<'a> {
    pub show_free_space: bool,
    pub refuse: &'a dyn Fn(&Entry) -> Option<String>,
    pub host: &'a HostRuntimeState,
    pub lenses: &'a LensConfig,
    pub sizes: Option<&'a DiskTree>,
    pub favorites: &'a [String],
    pub last_scan: Option<&'a DiskTree>,
    pub view_name: &'a mut String,
    pub is_local: bool,
    pub past_ms: Option<i64>,
    pub is_opening_scans: bool,
}

impl BrowseView<'_> {
    fn can_remove(&self) -> bool {
        self.is_local && self.past_ms.is_none() && !self.host.scan.running()
    }

    fn removal(&self, browse: &mut BrowseState) -> Removal {
        let has_items =
            !browse.selected.is_empty() && browse.selection().any(|row| row.item().is_some());
        Removal::new(self.can_remove() && has_items, || {
            browse.refusal(|item| (self.refuse)(&item.entry))
        })
    }

    fn has_sizes(&self, folder: &str) -> bool {
        self.sizes
            .is_some_and(|tree| tree.find_by_path(folder).is_some())
    }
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
    let mut route = std::mem::take(&mut pane.route);
    let mut at = Navigator {
        browse,
        route: &mut route,
    };
    let mut action = None;
    if pane.takes_keys {
        handle_page_keys(ui, &mut at);
    }
    if std::mem::take(&mut pane.focus_search_requested) {
        ui.memory_mut(|memory| memory.request_focus(filter_id()));
    }
    action = render_toolbar(ui, &mut at, &view, theme).or(action);
    action = pane
        .view_bar(ui, Resource::Disk, theme, |ui, pane| {
            render_lens_bar(ui, &mut at, pane, &mut view, theme)
        })
        .or(action);
    action = render_notices(ui, &at, &view, theme).or(action);
    let tables = pane
        .layouts
        .get(&Resource::Disk)
        .is_none_or(|views| views.contains(ViewPanel::Tree));
    if tables && at.browse.visible_rows().len() > 0 {
        egui::Panel::bottom("disk_actions")
            .resizable(false)
            .exact_size(FOOTER_HEIGHT)
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                let removal = view.removal(at.browse);
                action = render_footer(ui, at.browse, &view, &removal, theme).or(action.take());
            });
    }
    let mut shows_tree = false;
    pane.show_views(ui, Resource::Disk, theme, |ui, pane, panel, takes_keys| {
        let chosen = match panel {
            ViewPanel::Tree => {
                shows_tree = true;
                if takes_keys {
                    action = handle_tree_keys(ui, &mut at, view.can_remove()).or(action.take());
                }
                render_table(ui, &mut at, &view, theme)
            }
            ViewPanel::Treemap | ViewPanel::Sunburst => {
                let renderer = if panel == ViewPanel::Treemap {
                    TreeRenderer::Treemap(&mut pane.treemap_anim)
                } else {
                    TreeRenderer::Sunburst(&mut pane.sunburst_anim, at.browse.hovered.take())
                };
                render_chart(ui, &mut at, renderer, takes_keys, &view, theme)
            }
            ViewPanel::List | ViewPanel::Apps | ViewPanel::Groups => None,
        };
        action = chosen.or(action.take());
    });
    if !shows_tree {
        at.browse.clear_branches();
    }
    pane.route = route;
    action
}

fn filter_id() -> egui::Id {
    egui::Id::unique("browse_filter")
}

fn handle_page_keys(ui: &mut Ui, at: &mut Navigator<'_>) {
    let pressed = |modifiers: Modifiers, key: Key| ui.input_mut(|i| i.consume_key(modifiers, key));
    let browse = &mut *at.browse;
    if pressed(Modifiers::COMMAND, Key::L) {
        browse.address = Some(browse.folder.clone());
    } else if pressed(Modifiers::COMMAND, Key::ArrowUp) {
        browse.go_up(at.route);
    } else if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Period) {
        browse.show_hidden = !browse.show_hidden;
        browse.arrange();
    } else if pressed(Modifiers::NONE, Key::Slash) {
        ui.memory_mut(|memory| memory.request_focus(filter_id()));
    } else if pressed(Modifiers::NONE, Key::OpenBracket) {
        browse.go_back(at.route);
    } else if pressed(Modifiers::NONE, Key::CloseBracket) {
        browse.go_forward(at.route);
    }
}

fn handle_tree_keys(ui: &mut Ui, at: &mut Navigator<'_>, can_remove: bool) -> Option<BrowseAction> {
    let browse = &mut *at.browse;
    let rows = browse.visible_rows();
    let cursor = browse.cursor.as_deref().and_then(|p| rows.position(p));
    let pressed = |modifiers: Modifiers, key: Key| ui.input_mut(|i| i.consume_key(modifiers, key));
    if pressed(Modifiers::COMMAND, Key::Backspace) {
        if can_remove && browse.selection().any(|row| row.item().is_some()) {
            return Some(BrowseAction::Command(PathCommand::Trash));
        }
    } else if pressed(Modifiers::NONE, Key::ArrowLeft) {
        if let Some(i) = cursor
            && rows.expanded(i) == Some(true)
        {
            browse.toggle_folder(rows.row(i).key().to_owned());
        } else if let Some(i) = cursor
            && rows.depth(i) > 0
            && let Some(parent) = parent_of(rows.row(i).key())
        {
            let parent = parent.to_owned();
            browse.select_only(&parent);
        } else {
            browse.go_up(at.route);
        }
    } else if pressed(Modifiers::NONE, Key::Backspace) {
        browse.go_up(at.route);
    } else if pressed(Modifiers::COMMAND, Key::A) {
        browse.select_all();
    } else if let Some(i) = cursor
        && let Some(open) = rows.expanded(i)
        && pressed(Modifiers::NONE, Key::ArrowRight)
    {
        if !open {
            browse.toggle_folder(rows.row(i).key().to_owned());
        } else if i + 1 < rows.len() && rows.depth(i + 1) > rows.depth(i) {
            let child = rows.row(i + 1).key().to_owned();
            browse.select_only(&child);
        }
    } else if pressed(Modifiers::COMMAND, Key::ArrowDown)
        || pressed(Modifiers::NONE, Key::ArrowRight)
        || pressed(Modifiers::NONE, Key::Enter)
    {
        if let Some(row) = cursor.map(|index| rows.row(index).clone()) {
            return at.open_row(&row);
        }
    } else if let Some(next) = step_selection(ui, cursor, rows.len()) {
        if ui.input(|i| i.modifiers.shift) {
            browse.extend_to(next);
        } else {
            let key = rows.row(next).key().to_owned();
            browse.select_only(&key);
        }
    }
    let copies = ui.input(|i| i.events.iter().any(|event| matches!(event, Event::Copy)));
    if copies {
        let paths: Vec<_> = at.browse.selection().filter_map(path_of).collect();
        if !paths.is_empty() {
            ui.ctx().copy_text(paths.join("\n"));
        }
    }
    None
}

fn path_of(row: &BrowseRow) -> Option<&str> {
    row.item().map(|item| item.entry.path.as_str())
}

fn render_toolbar(
    ui: &mut Ui,
    at: &mut Navigator<'_>,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let mut action = None;
    let right_to_left = egui::Layout::right_to_left(egui::Align::Center);
    let is_one_row = ui.available_width() >= ONE_ROW_TOOLBAR;
    ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.y = heft_ui::PILL_HEIGHT;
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
        if arrow(ui, at.browse.can_go_up(at.route), "▲", tr!(up_folder)) {
            at.browse.go_up(at.route);
        }
        MenuButton::new(tr!(favorites))
            .config(stays_open())
            .ui(ui, |ui| {
                ui.set_width(350.);
                egui::ScrollArea::vertical()
                    .max_height(ui.ctx().content_rect().height() * 0.6)
                    .show(ui, |ui| {
                        action = render_favorites(ui, at, view, theme);
                    });
            });
        if is_one_row {
            ui.with_layout(right_to_left, |ui| {
                action = render_display_tools(ui, at, view, theme).or(action.take());
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    render_address(ui, at, view, theme);
                });
            });
        } else {
            render_address(ui, at, view, theme);
        }
    });
    if !is_one_row {
        let size = Vec2::new(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, right_to_left.with_main_wrap(true), |ui| {
            action = render_display_tools(ui, at, view, theme).or(action.take());
        });
    }
    action
}

fn render_display_tools(
    ui: &mut Ui,
    at: &mut Navigator<'_>,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let action = render_column_choice(ui, at.browse, view, theme);
    MenuButton::new(tr!(filter_views))
        .config(stays_open())
        .ui(ui, |ui| {
            ui.set_width(MENU_WIDTH);
            egui::ScrollArea::vertical()
                .max_height(ui.ctx().content_rect().height() * 0.6)
                .show(ui, |ui| {
                    render_facets(ui, at, view, theme);
                });
        });
    let browse = &mut at.browse;
    let filter = ui.add(
        egui::TextEdit::singleline(&mut browse.query)
            .id(filter_id())
            .hint_text(tr!(filter_folder))
            .desired_width(140.0),
    );
    if filter.changed() {
        browse.filter();
    }
    action
}

fn render_column_choice(
    ui: &mut Ui,
    browse: &mut BrowseState,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let list_width = std::mem::replace(&mut browse.list_width, f32::INFINITY);
    let fitting = fitting_columns(browse, list_width);
    let left_out: Vec<_> = browse
        .lens_columns()
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            let id = BrowseColumn::Lens(*index);
            fitting.iter().all(|column| column.id != id)
        })
        .map(|(_, name)| name.clone())
        .collect();
    let mut show_hidden = browse.show_hidden;
    let picker = LensPicker {
        lenses: view.lenses,
        resource: Resource::Disk,
        selected: browse.lens_columns(),
        left_out: &left_out,
        audit: None,
    };
    let (_, choice) = picker.show(ui, tr!(lens_columns), theme, |ui| {
        if !left_out.is_empty() {
            ui.label(RichText::new(tr!(dimmed_columns)).size(11.0).weak());
        }
        ui.checkbox(&mut show_hidden, tr!(show_dotfiles));
    });
    if show_hidden != browse.show_hidden {
        browse.show_hidden = show_hidden;
        browse.arrange();
    }
    match choice? {
        LensChoice::Set {
            dimension,
            selected,
        } => Some(BrowseAction::HideColumn {
            dimension,
            hidden: !selected,
        }),
        LensChoice::New => Some(BrowseAction::NewLens),
    }
}

fn render_lens_bar(
    ui: &mut Ui,
    at: &mut Navigator<'_>,
    pane: &PaneState,
    view: &mut BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let audit = view.host.scan.audit().filter(|_| view.past_ms.is_none());
    let bar = LensBar {
        lenses: view.lenses,
        resource: Resource::Disk,
        resource_name: tr!(disk),
        saved_view: pane.active_saved_view.as_deref(),
        view_name: view.view_name,
        is_grouped: true,
        audit: audit.map(|audit| &**audit),
    };
    let is_narrowed = !at.route.filters.is_empty() && at.route.next_groups().next().is_none();
    let folder = &at.browse.folder;
    let covered = view
        .sizes
        .is_some_and(|tree| tree.find_by_path(folder).is_some());
    let gather = &mut at.browse.gather;
    *gather &= covered && is_narrowed;
    let action = bar.show(ui, at.route, theme, |ui| {
        if is_narrowed {
            gather_choice(ui, gather, covered, theme);
        }
    });
    action.map(BrowseAction::LensBar)
}

fn render_notices(
    ui: &mut Ui,
    at: &Navigator<'_>,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let wants_groups = at.route.next_groups().next().is_some();
    let answered = at.browse.waiting_for().is_none() && !view.is_opening_scans;
    let source = at.browse.source();
    let (text, color) = if let Some(error) = &view.host.last_error {
        (error.clone(), theme.danger)
    } else if answered
        && source == RowSource::LastScan
        && view.past_ms.is_none()
        && at.browse.comparison().is_none()
    {
        (tr!(sizes_from_last_scan).to_owned(), theme.warn)
    } else if answered && wants_groups && source != RowSource::Groups {
        (tr!(scan_to_group).to_owned(), theme.accent)
    } else {
        return None;
    };
    let mut action = None;
    notice(ui, color, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(text).size(12.0).color(theme.text));
            if view.host.scan.running() {
                return;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let id = ui.scope_id().with("notice_scan");
                let label = tr!(scan_this_folder);
                if pill_button(ui, id, label, false, PillStyle::Subtle, theme).clicked() {
                    action = Some(BrowseAction::Scan(at.browse.folder.clone()));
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
        &with_shortcut(ui, tr!(edit_address), Key::L),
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
    let response = selectable_row(ui, 23.0, row.active, theme);
    let is_enabled = ui.is_enabled();
    response.widget_info(|| button_info(is_enabled, row.active, row.label));
    let rect = response.rect;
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
        FontId::monospace(11.5),
        theme.text_dim,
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

fn favorite_sizes(path: &str, current: Option<&DiskTree>, last: Option<&DiskTree>) -> String {
    let size = |tree: &DiskTree| {
        tree.find_by_path(path)
            .map(|id| tree.get(id).allocated_size)
    };
    let bytes = current.and_then(size);
    let change = bytes
        .zip(last.and_then(size))
        .and_then(|(now, before)| i64::try_from(i128::from(now) - i128::from(before)).ok())
        .map(format_bytes_signed);
    format!(
        "{:>10}  {:>11}",
        bytes.map(format_bytes).as_deref().unwrap_or("—"),
        change.as_deref().unwrap_or("—")
    )
}

fn render_favorites(
    ui: &mut Ui,
    at: &mut Navigator<'_>,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let current = view.host.scan.tree().map(AsRef::as_ref);
    let mut action =
        (current.is_some() && view.last_scan.is_none()).then_some(BrowseAction::LoadFavoriteSizes);
    let folder = &at.browse.folder;
    if ui
        .add_enabled(
            !view.favorites.contains(folder),
            egui::Button::new(tr!(add_current_folder)),
        )
        .clicked()
    {
        action = Some(BrowseAction::ToggleFavorite(folder.clone()));
    }
    if !view.favorites.is_empty() {
        heading(ui, tr!(favorite_sizes), theme);
    }
    let mut navigate = |ui: &mut Ui, path: &str, label: &str, icon, detail: &str| {
        let row = SideRow {
            label,
            detail,
            active: at.browse.folder == path,
            indent: 0.,
        };
        if side_row(ui, &row, theme, |ui, rect| {
            paint_icon(ui.painter(), rect, icon, theme.text_dim, 1.3);
        })
        .on_hover_text(path)
        .clicked()
        {
            at.open_folder(path);
            ui.close();
        }
    };
    for path in view.favorites {
        let (label, icon) = if path == &view.lenses.home {
            (tr!(home_folder), IconKind::HostLocal)
        } else {
            (
                path.rsplit('/')
                    .next()
                    .filter(|name| !name.is_empty())
                    .unwrap_or(path),
                IconKind::Folder,
            )
        };
        let detail = favorite_sizes(path, current, view.last_scan);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("×").on_hover_text(tr!(remove_favorite)).clicked() {
                    action = Some(BrowseAction::ToggleFavorite(path.clone()));
                }
                navigate(ui, path, label, icon, &detail);
            });
        });
    }

    let sample = view.host.telemetry_history.latest();
    let volumes = sample.map_or_else(Vec::new, |sample| sample.distinct_volumes("/"));
    if !volumes.is_empty() {
        ui.separator();
        heading(ui, tr!(volumes), theme);
    }
    for volume in volumes {
        let mount = volume.mount_point.as_str();
        let folder = mount.rsplit('/').next().filter(|name| !name.is_empty());
        let label = folder.unwrap_or(if volume.name.contains('/') {
            mount
        } else {
            &volume.name
        });
        let free = format_bytes(volume.available_bytes);
        navigate(
            ui,
            mount,
            label,
            IconKind::Disk,
            &format!(tr!(free_space_fmt), bytes = free),
        );
    }
    action
}

fn mark_row(ui: &mut Ui, row: &SideRow<'_>, mark: Option<&str>, theme: &Theme) -> egui::Response {
    let color = mark.map_or(theme.text_faint, |mark| theme.key_color(mark, 0));
    side_row(ui, row, theme, |ui, rect| {
        ui.painter().circle_filled(rect.center(), 3.6, color);
    })
}

pub struct MarkDrop {
    pub dimension: String,
    pub mark: String,
    pub pattern: String,
}

pub fn render_mark_dock(ui: &mut Ui, lenses: &LensConfig, theme: &Theme) -> Option<MarkDrop> {
    heading(ui, tr!(drop_mark), theme);
    let inside = ui.rect_contains_pointer(ui.available_rect_before_wrap());
    egui::ScrollArea::vertical()
        .id_salt("disk_mark_dock")
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for dim in lenses
                .dimensions_for(Resource::Disk)
                .filter(|d| d.derive.is_none())
            {
                heading(ui, &dim.dimension, theme);
                for mark in dim.known_marks() {
                    let row = SideRow {
                        label: mark,
                        detail: "",
                        active: false,
                        indent: 6.,
                    };
                    let response = mark_row(ui, &row, Some(mark), theme);
                    if !inside || response.dnd_hover_payload::<LensDragPayload>().is_none() {
                        continue;
                    }
                    let edge = egui::Stroke::new(1.5_f32, theme.accent);
                    ui.painter().rect_stroke(
                        response.rect,
                        cr(7.0),
                        edge,
                        egui::StrokeKind::Inside,
                    );
                    if let Some(item) = response.dnd_release_payload::<LensDragPayload>() {
                        return Some(MarkDrop {
                            dimension: dim.dimension.clone(),
                            mark: mark.to_owned(),
                            pattern: item.collapsed_path.clone(),
                        });
                    }
                }
            }
            None
        })
        .inner
}

fn render_facets(ui: &mut Ui, at: &mut Navigator<'_>, view: &BrowseView<'_>, theme: &Theme) {
    let audit = view.host.scan.audit();
    heading(ui, tr!(lens_filters), theme).on_hover_text(tr!(lens_filters_hint));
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
                    if mark_row(ui, &row, *mark, theme).clicked() {
                        at.route.toggle(name, *mark);
                    }
                }
            });
    }
}

fn render_chart(
    ui: &mut Ui,
    at: &mut Navigator<'_>,
    renderer: TreeRenderer<'_>,
    takes_keys: bool,
    view: &BrowseView<'_>,
    theme: &Theme,
) -> Option<BrowseAction> {
    let (chart, version) = at.browse.chart();
    let chart = chart.clone();
    let mut action = None;
    let folder = at.browse.folder.clone();
    let covered = view.has_sizes(&folder);
    if !covered || chart.children_of(chart.root).is_empty() {
        if takes_keys
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::Backspace)
                    || i.consume_key(Modifiers::NONE, Key::Escape)
            })
        {
            at.browse.go_up(at.route);
            return None;
        }
        card(ui, theme, |ui| {
            ui.set_min_size(ui.available_size());
            let is_ready = at.browse.waiting_for().is_none() && at.browse.error().is_none();
            let is_waiting = !is_ready || view.is_opening_scans || view.host.scan.running();
            if covered || is_waiting {
                action = render_status(ui, at.browse, at.route, view, true, theme);
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.25).min(60.0));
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
        .filter(|volume| {
            volume.mount_point == at.browse.folder
                && at.route.filters.is_empty()
                && view.past_ms.is_none()
                && at.browse.comparison().is_none()
        });
    let mut show_free = view.show_free_space;
    if let Some(volume) = volume
        && let Some(toggle) = Unused::Disk(volume.available_bytes).toggle(ui, &mut show_free, theme)
    {
        if toggle.changed() {
            action = Some(BrowseAction::ShowFreeSpace(show_free));
        }
        toggle.on_hover_text(format!(
            tr!(chart_free_space_hint),
            mount = volume.mount_point
        ));
    }
    let picture = TreeView {
        vtree: &chart,
        tree_version: version,
        focus_vid: chart.root,
        can_go_up: at.browse.can_go_up(at.route),
        selected_vid: at
            .browse
            .cursor
            .as_deref()
            .and_then(|key| chart.find_by_address(key)),
        unused: volume
            .filter(|_| show_free)
            .map_or(Unused::Hidden, |volume| {
                Unused::Disk(volume.available_bytes)
            }),
        is_scanning: view.host.scan.running(),
        takes_keys,
        change_shares: at.browse.change_shares(),
    };
    let touched = picture.show(ui, renderer, theme);
    if touched.go_up {
        at.browse.go_up(at.route);
    } else if let Some(id) = touched.clicked_vid {
        at.browse.open_in_chart(at.route, id);
    } else if let Some(id) = touched.focused_vid {
        at.browse.select_only(&chart.nodes[id].address);
    }
    let menu_for = touched.menu_vid.filter(|&id| id != chart.root);
    if let Some(node) = menu_for.and_then(|id| chart.get(id))
        && let VirtualNodeKind::Directory { path } | VirtualNodeKind::File { path } = &node.kind
    {
        action = Some(BrowseAction::OpenMenu(ChartItem {
            address: node.address.clone(),
            path: path.clone(),
            bytes: node.size,
            is_folder: matches!(node.kind, VirtualNodeKind::Directory { .. }),
        }));
    }
    action
}

fn columns(browse: &BrowseState) -> Vec<Column<'_, BrowseColumn>> {
    let column = |id, title, width| Column {
        id,
        title,
        width,
        grows: false,
        right_aligned: false,
        editable: false,
    };
    let number = |id, title, width| Column {
        right_aligned: true,
        ..column(id, title, width)
    };
    let name = Column {
        grows: true,
        ..column(BrowseColumn::Name, tr!(name), 170.0)
    };
    let change = browse
        .comparison()
        .map(|_| number(BrowseColumn::Change, tr!(change_column), 124.0));
    let lenses = browse
        .lens_columns()
        .iter()
        .enumerate()
        .map(|(index, name)| Column {
            editable: true,
            ..column(BrowseColumn::Lens(index), name.as_str(), 122.0)
        });
    let mut columns = vec![name];
    columns.extend(change);
    columns.push(number(BrowseColumn::Size, tr!(size), 104.0));
    columns.push(column(BrowseColumn::Modified, tr!(modified), 116.0));
    columns.extend(lenses);
    columns
}

fn fitting_columns(browse: &BrowseState, width: f32) -> Vec<Column<'_, BrowseColumn>> {
    let mut columns = columns(browse);
    let first_number = columns[1].id;
    let shrinks_by = columns[0].width - NARROWEST_NAME;
    let mut needed = 0.0;
    columns.retain(|column| {
        needed += column.width;
        let is_size = column.id == BrowseColumn::Size;
        let room = if is_size { width + shrinks_by } else { width };
        column.grows || column.id == first_number || needed <= room
    });
    let others: f32 = columns[1..].iter().map(|column| column.width).sum();
    columns[0].width = columns[0].width.min(width - others).max(NARROWEST_NAME);
    columns
}

pub(crate) fn date_text(seconds: i64) -> String {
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
            cell.text_from(left, name, words, theme.text);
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

struct Largest {
    bytes: Option<u64>,
    change: Option<u64>,
}

fn paint_share(cell: &Cell<'_>, bytes: u64, largest: Option<u64>, fill: Color32) {
    let share = bytes as f32 / largest.unwrap_or(1).max(1) as f32;
    let left = cell.rect.right() - cell.rect.width() * share;
    let bar = Rect::from_min_max(
        egui::pos2(left, cell.rect.top() + 4.0),
        egui::pos2(cell.rect.right() + 4.0, cell.rect.bottom() - 4.0),
    );
    cell.painter.rect_filled(bar, cr(3.0), fill);
}

fn paint_change(cell: &Cell<'_>, change: Change, largest: Option<u64>, theme: &Theme) {
    let bytes = format_bytes(change.magnitude());
    let (text, hue) = match change {
        Change::By(0) => (tr!(no_change).to_owned(), None),
        Change::By(moved) if moved > 0 => {
            let text = format!(tr!(grew_fmt), bytes = bytes);
            (text, Some(theme.growth_color()))
        }
        Change::By(_) => {
            let text = format!(tr!(shrank_fmt), bytes = bytes);
            (text, Some(theme.shrink_color()))
        }
        Change::OnlyBefore(_) => (format!(tr!(had_fmt), bytes = bytes), None),
        Change::OnlyAfter(_) => (tr!(not_in_earlier_scan).to_owned(), None),
        Change::TooSmallToTell => (tr!(too_small_to_tell).to_owned(), None),
    };
    if let Some(hue) = hue {
        paint_share(cell, change.magnitude(), largest, with_alpha(hue, 0.32));
        cell.text(&text, FontId::monospace(11.5), theme.text);
    } else {
        cell.text(&text, FontId::proportional(11.5), theme.text_dim);
    }
}

fn paint_cell(
    cell: &Cell<'_>,
    column: BrowseColumn,
    row: &BrowseRow,
    largest: &Largest,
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
            paint_share(cell, bytes, largest.bytes, with_alpha(theme.accent, 0.20));
            cell.text(&format_bytes(bytes), FontId::monospace(11.5), theme.text);
        }
        BrowseColumn::Change => {
            if let Some(change) = browse.change(row) {
                paint_change(cell, change, largest.change, theme);
            }
        }
        BrowseColumn::Modified => {
            let text = match row {
                BrowseRow::Item(item) => date_text(item.entry.modified),
                BrowseRow::Group(group) => format!(tr!(group_files_fmt), count = group.files),
            };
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
        let width = ui.available_width() - ui.spacing().scroll.allocated_width();
        at.browse.list_width = at.browse.list_width.min(width);
        if at.browse.visible_rows().len() == 0 {
            action = render_status(ui, at.browse, at.route, view, false, theme);
            return;
        }
        let browse = &mut *at.browse;
        let removal = view.removal(browse);
        let scroll_to = browse.scroll_target();
        let rows = browse.visible_rows();
        let largest = Largest {
            bytes: rows.items().filter_map(BrowseRow::bytes).max(),
            change: rows
                .items()
                .filter_map(|row| Some(browse.change(row)?.magnitude()))
                .max(),
        };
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
        let mut command = None;
        let table = DataTable {
            columns: &fitting_columns(browse, width),
            sorted_by: Some(browse.sort),
            row_count: rows.len(),
            row_height: ROW_HEIGHT,
            is_selected: &|row| browse.selected.contains(rows.row(row).key()),
            scroll_to,
        };
        let pointer = ui.pointer_interact_pos();
        let mut fold = None;
        let paint = |row: usize, column, mut cell: Cell<'_>| {
            if column == BrowseColumn::Name {
                let indent =
                    (rows.depth(row) as f32 * INDENT).min((cell.rect.width() - 52.).max(0.));
                cell.rect.min.x += indent;
                if let Some(open) = rows.expanded(row) {
                    let center = egui::pos2(cell.rect.left() + INDENT * 0.5, cell.rect.center().y);
                    let angle = if open {
                        std::f32::consts::FRAC_PI_2
                    } else {
                        0.
                    };
                    let color = if open && rows.failed(row) {
                        theme.danger
                    } else {
                        theme.text_dim
                    };
                    paint_triangle(cell.painter, center, 5., angle, color);
                    if pointer.is_some_and(|p| {
                        Rect::from_center_size(center, Vec2::new(INDENT, ROW_HEIGHT)).contains(p)
                    }) {
                        fold = Some(row);
                        if open && rows.failed(row) {
                            cell.text_from(
                                center.x + INDENT,
                                tr!(listing_unavailable),
                                FontId::proportional(11.),
                                theme.danger,
                            );
                            return;
                        }
                    }
                }
                cell.rect.min.x += INDENT;
            }
            let row = rows.row(row);
            paint_cell(&cell, column, row, &largest, browse, theme);
        };
        let menu = |row: usize, ui: &mut Ui| {
            let Some(item) = rows.row(row).item() else {
                return;
            };
            let menu = PathMenu {
                paths: &affected(&item.entry.path),
                marks: &item.marks,
                lenses: view.lenses,
                is_local: view.is_local,
                is_app: item.entry.is_app(),
                is_folder: item.entry.leads_to_folder(),
                removal: &removal,
            };
            if let Some(picked) = menu.show(ui) {
                command = Some(picked);
            }
        };
        let output = table.show(ui, theme, paint, menu);
        let edited = output.edited_cell.and_then(|(row, column)| {
            let BrowseColumn::Lens(index) = column else {
                return None;
            };
            Some(PathCommand::EditMark {
                dimension: browse.lens_columns().get(index)?.clone(),
                paths: affected(path_of(rows.row(row))?),
            })
        });
        let edits = edited.is_some();
        command = command.or(edited);
        let hovered = output
            .hovered_row
            .map(|row| address_key(rows.row(row).key()));
        if let Some(item) = output.dragged_row.and_then(|row| rows.row(row).item()) {
            let payload = LensDragPayload {
                path: item.entry.path.clone(),
                collapsed_path: collapse_home(&item.entry.path, &view.lenses.home),
                label: item.entry.name.clone(),
                bytes: item.bytes.unwrap_or(0),
                source_dimension: None,
            };
            egui::DragAndDrop::set_payload(ui.ctx(), payload);
        }
        if hovered.is_some() {
            browse.hovered = hovered;
        }
        if let Some(column) = output.clicked_header {
            browse.sort_by(column);
        }
        if let Some((row, _)) = output.clicked_row {
            let key = browse.visible_rows().row(row).key().to_owned();
            let (modifiers, secondary) =
                ui.input(|i| (i.modifiers, i.pointer.secondary_released()));
            if fold == Some(row) && !secondary {
                browse.select_only(&key);
                browse.toggle_folder(key);
            } else if (secondary || edits) && browse.selected.contains(&key) {
                browse.cursor = Some(key);
            } else if modifiers.command {
                browse.toggle_selected(&key);
            } else if modifiers.shift {
                browse.extend_to(row);
            } else {
                browse.select_only(&key);
            }
        }
        if let Some(row) = output.double_clicked_row
            && fold != Some(row)
        {
            let row = browse.visible_rows().row(row).clone();
            action = at.open_row(&row);
        }
        match command {
            Some(PathCommand::Open(path)) => {
                let row = at
                    .browse
                    .visible_rows()
                    .items()
                    .find(|row| row.key() == path)
                    .cloned();
                action = row.and_then(|row| at.open_row(&row));
            }
            Some(PathCommand::ShowOnly { dimension, mark }) => {
                at.route.narrow(&dimension, Some(&mark));
            }
            Some(PathCommand::ShowContents(folder)) => at.open_folder(&folder),
            Some(command) => action = Some(BrowseAction::Command(command)),
            None => {}
        }
    });
    action
}

fn render_status(
    ui: &mut Ui,
    browse: &BrowseState,
    route: &LensRoute,
    view: &BrowseView<'_>,
    for_chart: bool,
    theme: &Theme,
) -> Option<BrowseAction> {
    let waiting = browse.waiting_for();
    if waiting.is_some_and(|since| since < SPINNER_AFTER) {
        ui.ctx().request_repaint_after(SPINNER_AFTER);
    }
    let mut action = None;
    ui.vertical_centered(|ui| {
        ui.set_min_height(ui.available_height());
        ui.add_space(60.0);
        let line = |text: &str, color| RichText::new(text).size(14.0).color(color);
        if view.is_opening_scans {
            ui.spinner();
            ui.label(line(tr!(opening_scans), theme.text_dim));
            return;
        }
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
            Some(ListError::NotFound) if view.past_ms.is_some() => tr!(not_in_this_scan),
            Some(ListError::NotFound) => tr!(folder_gone),
            Some(ListError::Denied) => tr!(folder_denied),
            Some(ListError::NotAFolder) => tr!(not_a_folder),
            Some(ListError::Unavailable) => tr!(listing_unavailable),
            Some(ListError::System(message)) => message,
        };
        ui.label(line(text, theme.text));
        if browse.error() == Some(&ListError::Denied) && cfg!(target_os = "macos") && !for_chart {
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
    action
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
    removal: &Removal,
    theme: &Theme,
) -> Option<BrowseAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        let (count, bytes) = total_text(browse.selection());
        let summary = if count > 0 {
            format!(tr!(selected_total_fmt), count = count, bytes = bytes)
        } else {
            let (count, bytes) = total_text(browse.shown_roots());
            format!(tr!(items_total_fmt), count = count, bytes = bytes)
        };
        ui.set_min_height(26.0);
        let note = sizes_note(view);
        ui.label(RichText::new(summary).size(12.0).color(theme.text))
            .on_hover_text(&note);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let pill = |ui: &mut Ui, label: &str, style| {
                let id = ui.scope_id().with(("browse_footer", label));
                pill_button(ui, id, label, false, style, theme)
            };
            let button = |ui: &mut Ui, label: &str, style| pill(ui, label, style).clicked();
            let remove =
                |ui: &mut Ui, label: &str, style| removal.show(ui, |ui| pill(ui, label, style));
            if view.host.scan.running() {
                if button(ui, tr!(cancel_scan), PillStyle::Subtle) {
                    action = Some(BrowseAction::CancelScan);
                }
                ui.spinner();
            } else if *removal != Removal::Absent {
                if remove(ui, tr!(move_to_trash), PillStyle::Subtle) {
                    action = Some(BrowseAction::Command(PathCommand::Trash));
                }
                if ui.available_width() > WIDTH_TO_STAGE
                    && remove(ui, tr!(collect_for_cleanup), PillStyle::Ghost)
                {
                    action = Some(BrowseAction::Command(PathCommand::Stage));
                }
            } else if button(ui, tr!(scan_this_folder), PillStyle::Subtle) {
                action = Some(BrowseAction::Scan(browse.folder.clone()));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if view.host.scan.running() {
                    let progress = RichText::new(note).size(11.5).color(theme.text_faint);
                    ui.add(egui::Label::new(progress).truncate());
                    return;
                }
                let font = FontId::proportional(11.5);
                let note = ui.painter().layout_no_wrap(note, font, theme.text_faint);
                if note.size().x <= ui.available_width() {
                    ui.label(note);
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
    if let Some(past) = view.past_ms {
        return format!(tr!(sizes_from_snapshot_fmt), when = date_text(past / 1000));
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

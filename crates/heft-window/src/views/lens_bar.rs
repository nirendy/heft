use crate::state::incompatible_route_dimensions;
use egui::containers::menu::MenuButton;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, IntoAtoms, Response, RichText, Stroke, TextWrapMode, Ui};
use heft_core::Resource;
use heft_lenses::{
    CoverageAudit, DimensionDef, LensConfig, LensRoute, LensViewDef, ProcessGrouping,
};
use heft_ui::{
    PillStyle, Theme, chip_button, cr, pill_button, semibold, stays_open, tr, with_alpha,
};

const LONGEST_CHIP: usize = 32;
const LENS_LIST_WIDTH: f32 = 360.0;

pub struct LensBar<'a> {
    pub lenses: &'a LensConfig,
    pub resource: Resource,
    pub resource_name: &'a str,
    pub saved_view: Option<&'a str>,
    pub view_name: &'a mut String,
    pub grouping: Option<ProcessGrouping>,
    pub audit: Option<&'a CoverageAudit>,
}

pub enum LensBarAction {
    Changed,
    GroupProcesses(ProcessGrouping),
    NewLens,
    SaveView { name: String, route: LensRoute },
    RenameView { from: String, to: String },
    DeleteView(String),
    ApplyView(String),
}

enum Move {
    Swap(usize, usize),
    Replace(usize, String),
    Remove(usize),
}

fn chip(ui: &mut Ui, color: Color32, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(with_alpha(color, 0.22))
        .stroke(Stroke::new(1.0_f32, with_alpha(color, 0.6)))
        .corner_radius(cr(12.0))
        .inner_margin(egui::Margin::symmetric(5, 0))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = heft_ui::PILL_HEIGHT - 2.0;
            ui.spacing_mut().button_padding = egui::Vec2::new(4.0, 0.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                add(ui);
            });
        });
}

fn without_opened_groups(route: &LensRoute, view: &LensViewDef) -> LensRoute {
    let mut kept = route.clone();
    let is_saved = |lens: &String| view.route.filters.contains_key(lens);
    kept.filters
        .retain(|lens, _| is_saved(lens) || !route.arrange.contains(lens));
    kept
}

fn drop_lens(route: &mut LensRoute, index: usize) {
    let dimension = route.arrange.remove(index);
    route.filters.remove(&dimension);
}

fn rearrange(route: &mut LensRoute, change: Move) {
    match change {
        Move::Swap(a, b) => route.arrange.swap(a, b),
        Move::Remove(index) => drop_lens(route, index),
        Move::Replace(index, lens) => {
            if let Some(other) = route.arrange.iter().position(|used| *used == lens) {
                route.arrange.swap(index, other);
            } else {
                drop_lens(route, index);
                route.arrange.insert(index, lens);
            }
        }
    }
}

fn grouping_label(grouping: ProcessGrouping) -> &'static str {
    match grouping {
        ProcessGrouping::List => tr!(individual_processes),
        ProcessGrouping::Apps => tr!(apps),
        ProcessGrouping::Tree => tr!(parent_tree),
        ProcessGrouping::Name => tr!(same_name),
    }
}

pub(super) enum LensChoice {
    Set { dimension: String, selected: bool },
    New,
}

pub(super) struct LensPicker<'a> {
    pub lenses: &'a LensConfig,
    pub resource: Resource,
    pub selected: &'a [String],
    pub left_out: &'a [String],
    pub audit: Option<&'a CoverageAudit>,
}

impl LensPicker<'_> {
    pub fn show<'a>(
        &self,
        ui: &mut Ui,
        label: impl IntoAtoms<'a>,
        theme: &Theme,
        extras: impl FnOnce(&mut Ui),
    ) -> (Response, Option<LensChoice>) {
        let mut choice = None;
        let (button, _) = MenuButton::new(label).config(stays_open()).ui(ui, |ui| {
            lens_list(ui, |ui| {
                for lens in self.lenses.dimensions_for(self.resource) {
                    let mut selected = self.selected.contains(&lens.dimension);
                    let is_dim = self.left_out.contains(&lens.dimension);
                    let row = describe(lens, self.audit, is_dim, theme);
                    if ui.checkbox(&mut selected, row).changed() {
                        choice = Some(LensChoice::Set {
                            dimension: lens.dimension.clone(),
                            selected,
                        });
                    }
                }
            });
            ui.separator();
            extras(ui);
            if ui.button(tr!(new_lens)).clicked() {
                choice = Some(LensChoice::New);
                ui.close();
            }
        });
        (button, choice)
    }
}

fn lens_list(ui: &mut Ui, rows: impl FnOnce(&mut Ui)) {
    ui.set_max_width(LENS_LIST_WIDTH);
    ui.style_mut().wrap_mode = Some(TextWrapMode::Wrap);
    ui.spacing_mut().button_padding.y = 3.0;
    let height = ui.ctx().content_rect().height() * 0.6;
    egui::ScrollArea::vertical()
        .max_height(height)
        .show(ui, rows);
}

fn describe(
    lens: &DimensionDef,
    audit: Option<&CoverageAudit>,
    is_dim: bool,
    theme: &Theme,
) -> LayoutJob {
    let mut row = LayoutJob::default();
    let color = if is_dim { theme.text_faint } else { theme.text };
    let name = TextFormat::simple(FontId::new(13.0, semibold()), color);
    let detail = TextFormat::simple(FontId::proportional(12.0), theme.text_dim);
    row.append(&lens.dimension, 0.0, name);
    let question = lens.policy.question.trim();
    if !question.is_empty() {
        row.append(question, 8.0, detail.clone());
    }
    if let Some(effect) = audit.and_then(|audit| effect(audit, &lens.dimension)) {
        row.append(&format!("\n{effect}"), 0.0, detail);
    }
    row
}

fn percent(part: u64, total: u64) -> String {
    let share = part as f64 / total.max(1) as f64 * 100.0;
    if share > 0.0 && share < 1.0 {
        "<1".to_owned()
    } else {
        format!("{share:.0}")
    }
}

fn effect(audit: &CoverageAudit, lens: &str) -> Option<String> {
    let found = audit.dimension(lens)?;
    let share = percent(found.covered_bytes, found.total_bytes);
    let marks = found.mark_totals.iter();
    let marks = marks.filter(|(mark, ..)| mark.is_some()).count();
    Some(format!(tr!(lens_effect_fmt), share = share, marks = marks))
}

impl LensBar<'_> {
    pub fn show(
        self,
        ui: &mut Ui,
        route: &mut LensRoute,
        theme: &Theme,
        extras: impl FnOnce(&mut Ui),
    ) -> Option<LensBarAction> {
        let before = route.clone();
        let mut action = None;
        let picker = LensPicker {
            lenses: self.lenses,
            resource: self.resource,
            selected: &route.arrange,
            left_out: &[],
            audit: self.audit,
        };
        let arrow = RichText::new("▼").size(8.0).color(theme.text_dim);
        let (button, choice) = picker.show(ui, (tr!(group_by), arrow), theme, |_| {});
        button.on_hover_text(tr!(group_by_hint));
        match choice {
            Some(LensChoice::Set {
                dimension,
                selected: true,
            }) => route.arrange.push(dimension),
            Some(LensChoice::Set { dimension, .. }) => {
                let index = route.arrange.iter().position(|used| *used == dimension);
                if let Some(index) = index {
                    drop_lens(route, index);
                }
            }
            Some(LensChoice::New) => action = Some(LensBarAction::NewLens),
            None => {}
        }
        self.show_groups(ui, route, theme);
        if let Some(chosen) = self.show_process_grouping(ui, route, theme) {
            action = Some(LensBarAction::GroupProcesses(chosen));
        }
        self.show_filters(ui, route, theme);
        self.show_unmarked(ui, route);
        extras(ui);
        let foreign = incompatible_route_dimensions(route, self.lenses, self.resource);
        if !foreign.is_empty() {
            let text = format!(
                tr!(dimensions_not_tracked_for_fmt),
                resource = self.resource_name,
                dims = foreign.join(", ")
            );
            ui.label(RichText::new(text).size(11.5).color(theme.warn))
                .on_hover_text(tr!(dimensions_not_tracked_hint));
        }
        if let Some(chosen) = self.show_views(ui, route) {
            action = Some(chosen);
        }
        action.or_else(|| (*route != before).then_some(LensBarAction::Changed))
    }

    fn show_groups(&self, ui: &mut Ui, route: &mut LensRoute, theme: &Theme) {
        let mut change = None;
        let mut reopened = None;
        for (index, lens) in route.arrange.iter().enumerate() {
            if index > 0 {
                ui.label(RichText::new("›").color(theme.text_faint));
            }
            let open = route.filters.get(lens);
            let open = open.map(|mark| mark.as_deref().unwrap_or(tr!(unmarked)));
            let color = theme.key_color(open.unwrap_or(lens), 0);
            let text = open.map_or_else(|| lens.clone(), |mark| format!("{lens}: {mark}"));
            let is_long = text.chars().count() > LONGEST_CHIP;
            let full = is_long.then(|| text.clone());
            let text = if is_long {
                text.chars().take(LONGEST_CHIP - 1).chain(['…']).collect()
            } else {
                text
            };
            let text = RichText::new(text).size(12.0).strong();
            let text = text.color(theme.text);
            chip(ui, color, |ui| {
                let arrow = RichText::new("▼").size(8.0).color(theme.text_dim);
                let name = egui::Button::new((text, arrow)).frame(false);
                let (name, menu) = MenuButton::from_button(name)
                    .ui(ui, |ui| self.show_moves(ui, route, index, theme));
                if let Some(chosen) = menu.and_then(|menu| menu.inner) {
                    change = Some(chosen);
                }
                if let Some(hint) = full {
                    name.on_hover_text(hint);
                }
                let hint = if open.is_some() {
                    tr!(click_to_clear_filter)
                } else {
                    tr!(remove_lens_from_groups)
                };
                let clear = egui::Button::new("×").frame(false);
                let clear = clear.min_size(egui::vec2(18.0, 18.0));
                if ui.add(clear).on_hover_text(hint).clicked() {
                    if open.is_some() {
                        reopened = Some(lens.clone());
                    } else {
                        change = Some(Move::Remove(index));
                    }
                }
            });
        }
        if let Some(lens) = reopened {
            route.filters.remove(&lens);
        }
        if let Some(change) = change {
            rearrange(route, change);
        }
    }

    fn show_process_grouping(
        &self,
        ui: &mut Ui,
        route: &LensRoute,
        theme: &Theme,
    ) -> Option<ProcessGrouping> {
        let current = self.grouping?;
        if !route.arrange.is_empty() {
            ui.label(RichText::new("›").color(theme.text_faint));
        }
        let mut chosen = None;
        chip(ui, theme.text_faint, |ui| {
            let name = RichText::new(grouping_label(current)).size(12.0).strong();
            let arrow = RichText::new("▼").size(8.0).color(theme.text_dim);
            let button = egui::Button::new((name.color(theme.text), arrow)).frame(false);
            let (button, _) = MenuButton::from_button(button).ui(ui, |ui| {
                for grouping in [
                    ProcessGrouping::Apps,
                    ProcessGrouping::Tree,
                    ProcessGrouping::Name,
                    ProcessGrouping::List,
                ] {
                    let is_current = grouping == current;
                    if ui.radio(is_current, grouping_label(grouping)).clicked() {
                        chosen = (!is_current).then_some(grouping);
                        ui.close();
                    }
                }
            });
            button.on_hover_text(tr!(process_grouping_hint));
        });
        chosen
    }

    fn show_moves(
        &self,
        ui: &mut Ui,
        route: &LensRoute,
        index: usize,
        theme: &Theme,
    ) -> Option<Move> {
        let current = route.arrange.get(index)?;
        let mut change = None;
        lens_list(ui, |ui| {
            for lens in self.lenses.dimensions_for(self.resource) {
                let row = describe(lens, self.audit, false, theme);
                let is_current = lens.dimension == *current;
                if ui.selectable_label(is_current, row).clicked() && !is_current {
                    change = Some(Move::Replace(index, lens.dimension.clone()));
                }
            }
        });
        ui.separator();
        let last = route.arrange.len() - 1;
        if index > 0 && ui.button(tr!(move_lens_earlier)).clicked() {
            change = Some(Move::Swap(index - 1, index));
        }
        if index < last && ui.button(tr!(move_lens_later)).clicked() {
            change = Some(Move::Swap(index, index + 1));
        }
        if ui.button(tr!(remove_lens_from_groups)).clicked() {
            change = Some(Move::Remove(index));
        }
        if change.is_some() {
            ui.close();
        }
        change
    }

    fn show_filters(&self, ui: &mut Ui, route: &mut LensRoute, theme: &Theme) {
        let mut dropped = None;
        for (dimension, mark) in &route.filters {
            if route.arrange.contains(dimension) {
                continue;
            }
            let mark = mark.as_deref();
            let label = format!("{dimension}: {}  ×", mark.unwrap_or(tr!(unmarked)));
            let color = theme.key_color(mark.unwrap_or(dimension), 0);
            let button = chip_button(ui, &label, color, theme);
            if button.on_hover_text(tr!(click_to_clear_filter)).clicked() {
                dropped = Some(dimension.clone());
            }
        }
        if let Some(dimension) = dropped {
            route.filters.remove(&dimension);
        }
        if route.filters.len() > 1 && ui.button(tr!(clear_filters)).clicked() {
            route.filters.clear();
        }
    }

    fn show_unmarked(&self, ui: &mut Ui, route: &mut LensRoute) {
        if !route.filters.is_empty() {
            return;
        }
        let Some(lens) = route.arrange.first().cloned() else {
            return;
        };
        let Some(found) = self.audit.and_then(|audit| audit.dimension(&lens)) else {
            return;
        };
        let unmarked = found.total_bytes - found.covered_bytes;
        if unmarked == 0 {
            return;
        }
        let share = percent(unmarked, found.total_bytes);
        let button = ui.button(format!(tr!(unmarked_share_fmt), share = share));
        let hint = format!(tr!(show_unmarked_fmt), lens = lens);
        if button.on_hover_text(hint).clicked() {
            route.narrow(&lens, None);
        }
    }

    fn show_views(self, ui: &mut Ui, route: &LensRoute) -> Option<LensBarAction> {
        let mut action = None;
        let (lenses, resource, saved_view) = (self.lenses, self.resource, self.saved_view);
        let here = |view: &&LensViewDef| view.resource == resource;
        if route.is_empty() && !lenses.views.iter().any(|view| here(&view)) {
            return None;
        }
        let open = saved_view.and_then(|name| lenses.view_of(resource, name));
        let open = open.filter(|view| view.route.is_empty() || !route.is_empty());
        let edited = open.map(|view| without_opened_groups(route, view));
        let edited = edited.filter(|edited| open.is_some_and(|view| view.route != *edited));
        let is_edited = edited.is_some();
        let title = match open {
            Some(view) if is_edited => format!(tr!(view_edited_fmt), name = view.name),
            Some(view) => view.name.clone(),
            None => tr!(saved_views).to_owned(),
        };
        let menu = MenuButton::new(title).config(stays_open());
        menu.ui(ui, |ui| {
            ui.set_min_width(220.0);
            for view in lenses.views.iter().filter(here) {
                let is_open = open.is_some_and(|open| open.name == view.name);
                let row = ui.selectable_label(is_open, &view.name);
                if row.on_hover_text(&view.description).clicked() {
                    action = Some(LensBarAction::ApplyView(view.name.clone()));
                }
            }
            if let Some(view) = open {
                ui.separator();
                if let Some(route) = edited
                    && ui.button(tr!(update_view)).clicked()
                {
                    let name = view.name.clone();
                    action = Some(LensBarAction::SaveView { name, route });
                }
                ui.menu_button(tr!(delete_view), |ui| {
                    if ui
                        .button(format!(tr!(delete_named_fmt), name = view.name))
                        .clicked()
                    {
                        action = Some(LensBarAction::DeleteView(view.name.clone()));
                    }
                });
            }
            if open.is_some() || !route.is_empty() {
                ui.separator();
                action = self.show_view_name(ui, route, open).or(action.take());
            }
            if action.is_some() {
                ui.close();
            }
        });
        action
    }

    fn show_view_name(
        self,
        ui: &mut Ui,
        route: &LensRoute,
        open: Option<&LensViewDef>,
    ) -> Option<LensBarAction> {
        let entered = ui
            .horizontal(|ui| {
                let field = egui::TextEdit::singleline(self.view_name)
                    .hint_text(tr!(view_name))
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(200.0);
                let field = ui.add(field);
                let enter = |i: &mut egui::InputState| {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                };
                field.lost_focus() && ui.input_mut(enter)
            })
            .inner;
        let name = self.view_name.trim();
        let taken = self.lenses.view(name).filter(|_| !name.is_empty());
        let is_free = !name.is_empty() && taken.is_none();
        let save = |name: &str| {
            let (name, route) = (name.to_owned(), route.clone());
            Some(LensBarAction::SaveView { name, route })
        };
        let can_save = is_free && !route.is_empty();
        let mut action = None;
        ui.horizontal(|ui| {
            match taken {
                Some(view) if view.resource == self.resource && !route.is_empty() => {
                    if ui.button(tr!(replace_view)).clicked() {
                        action = save(&view.name);
                    }
                }
                _ => {
                    let button = ui.add_enabled(can_save, egui::Button::new(tr!(save_view)));
                    if button.clicked() || (entered && can_save) {
                        action = save(name);
                    }
                }
            }
            if let Some(open) = open {
                let is_own = taken.is_some_and(|view| view.name == open.name);
                let can_rename = is_free || (is_own && name != open.name);
                let rename = ui.add_enabled(can_rename, egui::Button::new(tr!(rename)));
                if rename.clicked() {
                    action = Some(LensBarAction::RenameView {
                        from: open.name.clone(),
                        to: name.to_owned(),
                    });
                }
            }
        });
        if let Some(view) = taken {
            let resource = crate::state::ResourceTab::from(view.resource).label();
            let text = format!(
                tr!(view_name_taken_fmt),
                name = view.name,
                resource = resource
            );
            ui.horizontal_wrapped(|ui| ui.label(RichText::new(text).size(11.5)));
        }
        action
    }
}

pub fn gather_choice(ui: &mut Ui, gather: &mut bool, covered: bool, theme: &Theme) {
    ui.separator();
    for (wanted, label) in [(false, tr!(folders)), (true, tr!(matching_places))] {
        let hint = if covered {
            tr!(matching_places_hint)
        } else {
            tr!(matching_places_need_scan)
        };
        ui.add_enabled_ui(covered || !wanted, |ui| {
            let id = ui.scope_id().with(("browse_layout", wanted));
            let button = pill_button(ui, id, label, *gather == wanted, PillStyle::Subtle, theme);
            let button = if wanted {
                button.on_hover_text(hint).on_disabled_hover_text(hint)
            } else {
                button
            };
            if button.clicked() {
                *gather = wanted;
            }
        });
    }
}

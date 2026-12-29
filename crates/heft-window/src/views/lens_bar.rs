use crate::state::incompatible_route_dimensions;
use egui::containers::menu::{MenuButton, MenuConfig};
use egui::{Color32, PopupCloseBehavior, RichText, Stroke, Ui};
use heft_core::Resource;
use heft_lenses::{LensConfig, LensRoute, LensViewDef};
use heft_ui::{PillStyle, Theme, cr, pill_button, tr, with_alpha};

const ROW_HEIGHT: f32 = 26.0;

pub struct LensBar<'a> {
    pub lenses: &'a LensConfig,
    pub resource: Resource,
    pub resource_name: &'a str,
    pub saved_view: Option<&'a str>,
    pub view_name: &'a mut String,
    pub is_grouped: bool,
}

pub enum LensBarAction {
    Changed,
    NewLens,
    SaveView { name: String, route: LensRoute },
    RenameView { from: String, to: String },
    DeleteView(String),
    ApplyView(String),
}

fn chip(ui: &mut Ui, color: Color32, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(with_alpha(color, 0.22))
        .stroke(Stroke::new(1.0_f32, with_alpha(color, 0.6)))
        .corner_radius(cr(12.0))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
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
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().interact_size.y = ROW_HEIGHT;
            let title = RichText::new(tr!(group_by)).size(12.0);
            let title = egui::Button::new(title.color(theme.text_dim)).frame(false);
            ui.add(title.sense(egui::Sense::hover()))
                .on_hover_text(tr!(group_by_hint));
            self.show_groups(ui, route, theme);
            if self.show_add(ui, route) {
                action = Some(LensBarAction::NewLens);
            }
            self.show_filters(ui, route, theme);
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
        });
        action.or_else(|| (*route != before).then_some(LensBarAction::Changed))
    }

    fn show_groups(&self, ui: &mut Ui, route: &mut LensRoute, theme: &Theme) {
        let mut swap = None;
        let mut dropped = None;
        let count = route.arrange.len();
        for (index, dimension) in route.arrange.iter().enumerate() {
            if index > 0 {
                ui.label(RichText::new("›").color(theme.text_faint));
            }
            let is_dim = !self.is_grouped || route.filters.contains_key(dimension);
            let color = if is_dim {
                theme.text_faint
            } else {
                theme.key_color(dimension, 0)
            };
            chip(ui, color, |ui| {
                let text = RichText::new(dimension).size(12.0).strong();
                let name = ui.label(text.color(if is_dim { theme.text_dim } else { theme.text }));
                if !self.is_grouped {
                    name.on_hover_text(tr!(groups_not_shown_hint));
                }
                let button = |ui: &mut Ui, sign: &str, hint: &str| {
                    ui.small_button(sign).on_hover_text(hint).clicked()
                };
                if index > 0 && button(ui, "◀", tr!(move_earlier_in_route)) {
                    swap = Some((index - 1, index));
                }
                if index + 1 < count && button(ui, "▶", tr!(move_later_in_route)) {
                    swap = Some((index, index + 1));
                }
                if button(ui, "×", tr!(remove_dimension_from_route)) {
                    dropped = Some(index);
                }
            });
        }
        if let Some((a, b)) = swap {
            route.arrange.swap(a, b);
        }
        if let Some(index) = dropped {
            route.arrange.remove(index);
        }
    }

    fn show_add(&self, ui: &mut Ui, route: &mut LensRoute) -> bool {
        let mut wants_new = false;
        ui.menu_button(tr!(add_lens), |ui| {
            for dim in self.lenses.dimensions_for(self.resource) {
                let is_free = !route.arrange.contains(&dim.dimension);
                let row = ui.add_enabled(is_free, egui::Button::new(&dim.dimension));
                if row.on_hover_text(&dim.policy.question).clicked() {
                    route.arrange.push(dim.dimension.clone());
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(tr!(new_lens)).clicked() {
                wants_new = true;
                ui.close();
            }
        });
        wants_new
    }

    fn show_filters(&self, ui: &mut Ui, route: &mut LensRoute, theme: &Theme) {
        if route.filters.is_empty() {
            return;
        }
        ui.separator();
        let mut dropped = None;
        for (dimension, mark) in &route.filters {
            let mark = mark.as_deref();
            let label = format!("{dimension}: {}  ×", mark.unwrap_or(tr!(unmarked)));
            let color = theme.key_color(mark.unwrap_or(dimension), 0);
            let button = egui::Button::new(RichText::new(label).size(12.0).color(theme.text))
                .fill(with_alpha(color, 0.24))
                .corner_radius(cr(12.0));
            let hint = tr!(click_to_clear_filter);
            if ui.add(button).on_hover_text(hint).clicked() {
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

    fn show_views(self, ui: &mut Ui, route: &LensRoute) -> Option<LensBarAction> {
        let mut action = None;
        let (lenses, resource, saved_view) = (self.lenses, self.resource, self.saved_view);
        let here = |view: &&LensViewDef| view.resource == resource;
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
        let stays_open = MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
        let menu = MenuButton::new(title).config(stays_open);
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

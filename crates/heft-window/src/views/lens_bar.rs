use crate::state::incompatible_route_dimensions;
use egui::{Color32, RichText, Stroke, Ui};
use heft_core::Resource;
use heft_lenses::{LensConfig, LensRoute};
use heft_ui::{PillStyle, Theme, cr, pill_button, tr, with_alpha};

const ROW_HEIGHT: f32 = 26.0;

pub struct LensBar<'a> {
    pub lenses: &'a LensConfig,
    pub resource: Resource,
    pub resource_name: &'a str,
    pub saved_view: Option<&'a str>,
    pub view_name: &'a mut String,
}

pub enum LensBarAction {
    Changed,
    NewLens,
    SaveView(String),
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

pub(super) enum LensChoice {
    Set { dimension: String, selected: bool },
    New,
}

fn picker_menu() -> egui::menu::MenuConfig {
    egui::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
}

pub(super) fn lens_picker(
    ui: &mut Ui,
    label: &str,
    lenses: &LensConfig,
    resource: Resource,
    selected: &[String],
    extras: impl FnOnce(&mut Ui),
) -> (egui::Response, Option<LensChoice>) {
    let mut choice = None;
    let (button, _) = egui::menu::MenuButton::new(label)
        .config(picker_menu())
        .ui(ui, |ui| {
            ui.set_max_width(360.0);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            egui::ScrollArea::vertical()
                .max_height(300.0)
                .show(ui, |ui| {
                    for dim in lenses.dimensions_for(resource) {
                        let mut checked = selected.contains(&dim.dimension);
                        let name = RichText::new(&dim.dimension).strong();
                        let question = dim.policy.question.trim();
                        let label = if question.is_empty() {
                            name.into()
                        } else {
                            egui::WidgetText::concat(
                                ui,
                                [name, RichText::new(format!("  {question}")).size(12.0)],
                            )
                        };
                        if ui.checkbox(&mut checked, label).changed() {
                            choice = Some(LensChoice::Set {
                                dimension: dim.dimension.clone(),
                                selected: checked,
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
            let (button, choice) = lens_picker(
                ui,
                tr!(group_by),
                self.lenses,
                self.resource,
                &route.arrange,
                |_| {},
            );
            button.on_hover_text(tr!(group_by_hint));
            match choice {
                Some(LensChoice::Set {
                    dimension,
                    selected,
                }) => {
                    if selected {
                        route.arrange.push(dimension);
                    } else {
                        route.arrange.retain(|item| item != &dimension);
                    }
                }
                Some(LensChoice::New) => action = Some(LensBarAction::NewLens),
                None => {}
            }
            self.show_groups(ui, route, theme);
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
            if let Some(chosen) = self.show_views(ui, route, theme) {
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
            let is_open = route.filters.contains_key(dimension);
            let color = if is_open {
                theme.text_faint
            } else {
                theme.key_color(dimension, 0)
            };
            chip(ui, color, |ui| {
                let text = RichText::new(dimension).size(12.0).strong();
                ui.label(text.color(if is_open { theme.text_dim } else { theme.text }));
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

    fn show_views(self, ui: &mut Ui, route: &LensRoute, theme: &Theme) -> Option<LensBarAction> {
        let mut action = None;
        let mut views = self
            .lenses
            .views
            .iter()
            .filter(|view| view.resource == self.resource)
            .peekable();
        if route.is_empty() && views.peek().is_none() {
            return None;
        }
        let active = self.saved_view.filter(|name| {
            views
                .clone()
                .any(|view| view.name == *name && view.route == *route)
        });
        let menu =
            egui::menu::MenuButton::new(active.unwrap_or(tr!(saved_views))).config(picker_menu());
        menu.ui(ui, |ui| {
            ui.set_min_width(220.0);
            for view in views {
                let is_active = active == Some(view.name.as_str());
                let row = ui.selectable_label(is_active, &view.name);
                if row.on_hover_text(&view.description).clicked() {
                    action = Some(LensBarAction::ApplyView(view.name.clone()));
                    ui.close();
                }
            }
            if route.is_empty() {
                return;
            }
            ui.separator();
            let conflict = ui.horizontal(|ui| {
                let name = egui::TextEdit::singleline(self.view_name)
                    .hint_text(tr!(view_name))
                    .desired_width(130.0);
                let field = ui.add(name);
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let name = self.view_name.trim();
                let conflict = self
                    .lenses
                    .views
                    .iter()
                    .any(|view| view.name == name && view.resource != self.resource);
                let can_save = !name.is_empty() && !conflict;
                let save = ui.add_enabled(can_save, egui::Button::new(tr!(save_view)));
                if can_save && (save.clicked() || entered) {
                    action = Some(LensBarAction::SaveView(name.to_owned()));
                    ui.close();
                }
                conflict
            });
            if conflict.inner {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                ui.label(
                    RichText::new(tr!(view_name_taken))
                        .size(12.0)
                        .color(theme.warn),
                );
            }
        });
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

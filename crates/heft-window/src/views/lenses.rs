use crate::state::{LensDraft, LensStudioState, OpenMark, RulesRemoval};
use crate::views::mark_editor::pick_mark;
use egui::containers::menu::MenuButton;
use egui::{Align, Button, Key, Layout, RichText, ScrollArea, TextEdit, TextStyle, Ui};
use heft_core::Resource;
use heft_core::format::expand_home;
use heft_lenses::{DeriveRule, DimensionDef, LensConfig, LensEdit, LensEngine};
use heft_ui::{
    IconKind, PillStyle, Theme, badge, card, icon_pill_button, page_header, pill_button,
    stays_open, tr, with_alpha,
};
use std::collections::BTreeSet;

const LENS_LIST_WIDTH: f32 = 220.0;
const FIND_WIDTH: f32 = 260.0;
const SOURCE_WIDTH: f32 = 160.0;
const RULE_WIDTH: f32 = 420.0;
const SMALL: f32 = 11.5;

pub enum LensesAction {
    Save,
    New,
    Edit(LensEdit),
}

struct Field<'a> {
    saved: &'a str,
    hint: &'a str,
    style: TextStyle,
    width: f32,
}

struct Page<'a> {
    studio: &'a mut LensStudioState,
    lenses: &'a LensConfig,
    lens: &'a DimensionDef,
    theme: &'a Theme,
    action: Option<LensesAction>,
}

pub fn render_lenses(
    ui: &mut Ui,
    studio: &mut LensStudioState,
    lenses: &LensConfig,
    engine: &LensEngine,
    theme: &Theme,
) -> Option<LensesAction> {
    let mut action = None;
    page_header(ui, IconKind::Lenses, tr!(lenses), theme, |ui| {
        note(ui, tr!(lenses_for_all_hosts), theme);
        if studio.dirty {
            let fill = with_alpha(theme.warn, 0.24);
            badge(ui, tr!(unsaved_changes), fill, theme.warn);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let id = ui.scope_id().with("save_lenses");
                let save = pill_button(ui, id, tr!(save), false, PillStyle::Primary, theme);
                if save.clicked() {
                    action = Some(LensesAction::Save);
                }
            });
        }
    });

    let height = ui.available_height();
    let mut shown = studio.selected_dim_idx;
    ui.horizontal_top(|ui| {
        let down = Layout::top_down(Align::Min);
        ui.allocate_ui_with_layout(egui::vec2(LENS_LIST_WIDTH, height), down, |ui| {
            card(ui, theme, |ui| {
                ui.set_width(ui.available_width());
                ScrollArea::vertical().id_salt("lens_list").show(ui, |ui| {
                    for (index, lens) in lenses.dimensions.iter().enumerate() {
                        if lens_row(ui, lens, index == shown, theme) {
                            shown = index;
                        }
                    }
                    ui.add_space(6.0);
                    let id = ui.scope_id().with("new_lens");
                    let style = PillStyle::Subtle;
                    let new = tr!(new_lens);
                    if icon_pill_button(ui, id, IconKind::Plus, new, false, style, theme).clicked()
                    {
                        action = Some(LensesAction::New);
                    }
                });
            });
        });
        let at = studio.selected_dim_idx;
        let Some(lens) = lenses.dimensions.get(at) else {
            return;
        };
        let mut page = Page {
            studio,
            lenses,
            lens,
            theme,
            action: None,
        };
        let room = egui::vec2(ui.available_width(), height);
        ui.allocate_ui_with_layout(room, down, |ui| {
            ui.push_id(("lens", at), |ui| {
                card(ui, theme, |ui| {
                    ui.set_min_width(ui.available_width());
                    shown = page.show(ui, engine).unwrap_or(shown);
                });
            });
        });
        action = page.action.or(action.take());
    });
    if shown != studio.selected_dim_idx {
        studio.selected_dim_idx = shown;
        studio.find.clear();
    }
    action
}

fn note(ui: &mut Ui, text: &str, theme: &Theme) {
    ui.label(RichText::new(text).size(SMALL).color(theme.text_dim));
}

fn heading(ui: &mut Ui, text: &str, theme: &Theme) {
    ui.add_space(4.0);
    let text = RichText::new(text).size(SMALL).strong();
    ui.label(text.color(theme.text_dim));
}

fn lens_row(ui: &mut Ui, lens: &DimensionDef, is_shown: bool, theme: &Theme) -> bool {
    let name = RichText::new(&lens.dimension).size(13.0).color(theme.text);
    let name = Button::selectable(is_shown, name).truncate();
    let row = Layout::top_down_justified(Align::Min);
    let name = ui.with_layout(row, |ui| ui.add(name)).inner;
    name.on_hover_text(&lens.policy.question).clicked()
}

fn blank_field(hint: &str) -> Field<'_> {
    Field {
        saved: "",
        hint,
        style: TextStyle::Monospace,
        width: RULE_WIDTH,
    }
}

impl Page<'_> {
    fn edit(&mut self, edit: LensEdit) {
        self.action = Some(LensesAction::Edit(edit));
    }

    fn field(
        &mut self,
        ui: &mut Ui,
        key: impl std::hash::Hash + std::fmt::Debug,
        field: &Field<'_>,
        edit: impl FnOnce(String) -> LensEdit,
    ) {
        let id = ui.scope_id().with(key);
        let lens = &self.lens.dimension;
        let is_here = |draft: &&LensDraft| draft.id == id && draft.lens == *lens;
        let draft = self.studio.draft.as_ref().filter(is_here);
        let is_refused = draft.is_some_and(|draft| draft.is_refused);
        let color = is_refused.then_some(self.theme.warn);
        let mut text = draft.map_or_else(|| field.saved.to_owned(), |draft| draft.text.clone());
        let response = ui.add(
            TextEdit::singleline(&mut text)
                .id(id)
                .font(field.style.clone())
                .text_color_opt(color)
                .hint_text(field.hint)
                .align(egui::Align2::LEFT_CENTER)
                .desired_width(field.width.min(ui.available_width() - 40.0)),
        );
        if response.changed() {
            self.studio.draft = Some(LensDraft {
                id,
                lens: lens.clone(),
                edit: edit(text.trim().to_owned()),
                text,
                is_refused: false,
            });
        }
        if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Escape)) {
            self.studio.draft = None;
        }
    }

    fn show(&mut self, ui: &mut Ui, engine: &LensEngine) -> Option<usize> {
        self.show_head(ui);
        ui.separator();
        let mut found = None;
        let query = self.studio.find.trim().to_lowercase();
        let is_path = query.starts_with(['~', '/']);
        ScrollArea::vertical()
            .id_salt("lens_marks")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if is_path {
                    found = self.show_path(ui, engine);
                    ui.separator();
                }
                let known = self.lens.known_marks();
                let marks: Vec<&str> = known
                    .iter()
                    .copied()
                    .filter(|mark| is_path || self.mentions(mark, &query))
                    .collect();
                let is_only = !query.is_empty() && marks.len() == 1;
                for mark in marks {
                    self.show_mark(ui, mark, &known, is_only);
                }
                ui.add_space(4.0);
                let field = Field {
                    style: TextStyle::Body,
                    ..blank_field(tr!(add_a_mark))
                };
                self.field(ui, "add_mark", &field, LensEdit::AddMark);
                self.show_each(ui);
            });
        found
    }

    fn show_head(&mut self, ui: &mut Ui) {
        let lens = self.lens;
        ui.horizontal(|ui| {
            let field = Field {
                saved: &lens.dimension,
                hint: tr!(lens_name),
                style: TextStyle::Heading,
                width: 280.0,
            };
            self.field(ui, "name", &field, LensEdit::Rename);
            if self.lenses.dimensions.len() > 1 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(tr!(delete_lens)).clicked() {
                        self.studio.removal = Some(RulesRemoval::Lens(lens.dimension.clone()));
                    }
                });
            }
        });
        let question = Field {
            saved: &lens.policy.question,
            hint: tr!(what_question_does_it_answer),
            style: TextStyle::Body,
            width: RULE_WIDTH,
        };
        self.field(ui, "question", &question, LensEdit::Ask);
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            note(ui, tr!(lens_used_for), self.theme);
            let used = |used: &Resource| self.lenses.is_used(&lens.dimension, *used);
            let is_last = Resource::ALL.into_iter().filter(used).count() == 1;
            for resource in Resource::ALL {
                let source = lens.derive.as_ref().map(|derive| derive.from.as_str());
                let missing = source.filter(|name| !self.lenses.is_used(name, resource));
                let mut is_used = lens.applies_to(resource) && missing.is_none();
                let can_change = missing.is_none() && !(is_used && is_last);
                let choice = egui::Checkbox::new(&mut is_used, resource.label());
                let mut choice = ui.add_enabled(can_change, choice);
                if let Some(source) = missing {
                    let resource = resource.label();
                    let why = format!(
                        tr!(source_not_used_fmt),
                        source = source,
                        resource = resource
                    );
                    choice = choice.on_disabled_hover_text(why);
                }
                if choice.changed() {
                    self.edit(LensEdit::UseFor(resource, is_used));
                }
            }
            ui.add_space(12.0);
            self.show_source(ui);
        });
        ui.add_space(4.0);
        let find = TextEdit::singleline(&mut self.studio.find)
            .hint_text(tr!(find_mark_or_path))
            .align(egui::Align2::LEFT_CENTER)
            .desired_width(FIND_WIDTH);
        ui.add(find).on_hover_text(tr!(find_mark_or_path_hint));
    }

    fn show_source(&mut self, ui: &mut Ui) {
        let lens = self.lens;
        let source = lens.derive.as_ref().map(|derive| derive.from.as_str());
        if ui.available_size_before_wrap().x < SOURCE_WIDTH {
            ui.end_row();
        }
        note(ui, tr!(lens_follows), self.theme);
        let followers = self.lenses.followers(&lens.dimension);
        let mut chosen = source;
        egui::ComboBox::from_id_salt("follows")
            .selected_text(source.unwrap_or(tr!(follows_nothing)))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut chosen, None, tr!(follows_nothing));
                for known in &self.lenses.dimensions {
                    let name = known.dimension.as_str();
                    if name != lens.dimension && !followers.contains(&name) {
                        ui.selectable_value(&mut chosen, Some(name), name);
                    }
                }
            })
            .response
            .on_hover_text(tr!(lens_follows_hint));
        if chosen == source {
            return;
        }
        let to = chosen.map(str::to_owned);
        match &lens.derive {
            Some(derive) if !derive.map.is_empty() => {
                self.studio.removal = Some(RulesRemoval::Links {
                    lens: lens.dimension.clone(),
                    to,
                });
            }
            _ => self.edit(LensEdit::Follow(to)),
        }
    }

    fn show_path(&mut self, ui: &mut Ui, engine: &LensEngine) -> Option<usize> {
        let path = expand_home(self.studio.find.trim(), &self.lenses.home);
        let mut found = None;
        egui::Grid::new("path_marks")
            .num_columns(3)
            .spacing([16.0, 4.0])
            .show(ui, |ui| {
                for row in engine.explain_path(&path) {
                    let is_shown = row.dimension == self.lens.dimension;
                    if ui.selectable_label(is_shown, &row.dimension).clicked() {
                        let mut lenses = self.lenses.dimensions.iter();
                        found = lenses.position(|lens| lens.dimension == row.dimension);
                        self.studio.open_mark = row.mark.as_deref().map(OpenMark::new);
                    }
                    let color = match &row.mark {
                        Some(mark) => self.theme.key_color(mark, 0),
                        None => self.theme.text_faint,
                    };
                    let mark = row.mark.as_deref().unwrap_or(tr!(unmarked));
                    ui.label(RichText::new(mark).color(color));
                    note(ui, row.rule.as_deref().unwrap_or_default(), self.theme);
                    ui.end_row();
                }
            });
        found
    }

    fn links<'a>(&'a self, mark: &'a str) -> impl Iterator<Item = &'a str> {
        let links = self.lens.derive.iter().flat_map(|derive| &derive.map);
        let links = links.filter(move |(_, linked)| *linked == mark);
        links.map(|(source, _)| source.as_str())
    }

    fn rules(&self, mark: &str) -> &[String] {
        self.lens.marks.get(mark).map_or(&[], Vec::as_slice)
    }

    fn mentions(&self, mark: &str, query: &str) -> bool {
        let says = |text: &str| text.to_lowercase().contains(query);
        says(mark) || self.rules(mark).iter().any(|rule| says(rule)) || self.links(mark).any(says)
    }

    fn show_mark(&mut self, ui: &mut Ui, mark: &str, known: &BTreeSet<&str>, is_only: bool) {
        let open = &mut self.studio.open_mark;
        if is_only && open.as_ref().is_none_or(|open| open.name != mark) {
            *open = Some(OpenMark::new(mark));
        }
        let open = open.as_ref().filter(|open| open.name == mark);
        let open = open.map(|open| open.id);
        let is_open = open.is_some();
        let rules = self.rules(mark).len();
        let links = self.links(mark).count();
        let mut parts = Vec::new();
        match rules {
            0 => {}
            1 => parts.push(tr!(one_rule).to_owned()),
            _ => parts.push(format!(tr!(rules_count_fmt), count = rules)),
        }
        if let Some(derive) = self.lens.derive.as_ref().filter(|_| links > 0) {
            let from = &derive.from;
            parts.push(format!(tr!(links_count_fmt), count = links, source = from));
        }
        let dot = RichText::new("●").color(self.theme.key_color(mark, 0));
        let name = RichText::new(mark).size(13.0).color(self.theme.text);
        let count = RichText::new(parts.join(" · ")).size(SMALL);
        let row = Button::selectable(is_open, (dot, name))
            .right_text(count.color(self.theme.text_dim))
            .min_size(egui::vec2(0.0, 24.0));
        let justified = Layout::top_down_justified(Align::Min);
        if ui.with_layout(justified, |ui| ui.add(row)).inner.clicked() {
            self.studio.open_mark = (!is_open).then(|| OpenMark::new(mark));
            self.studio.link_draft.clear();
        }
        if let Some(id) = open {
            ui.push_id(id, |ui| {
                ui.indent("mark", |ui| self.show_open_mark(ui, mark, known));
            });
            ui.add_space(8.0);
        }
    }

    fn show_open_mark(&mut self, ui: &mut Ui, mark: &str, known: &BTreeSet<&str>) {
        let lens = self.lens;
        ui.horizontal(|ui| {
            let field = Field {
                saved: mark,
                hint: tr!(mark_name),
                style: TextStyle::Body,
                width: 240.0,
            };
            self.field(ui, "mark_name", &field, |name| LensEdit::RenameMark {
                mark: mark.to_owned(),
                name,
            });
            if ui.button(tr!(delete_mark)).clicked() {
                self.studio.removal = Some(RulesRemoval::Mark {
                    lens: lens.dimension.clone(),
                    mark: mark.to_owned(),
                });
            }
        });
        heading(ui, tr!(rules), self.theme);
        let rules = lens.marks.get(mark).map_or(&[][..], Vec::as_slice);
        self.show_rules(ui, rules, |rule, to| LensEdit::ChangeRule {
            mark: mark.to_owned(),
            rule: rule.to_owned(),
            to,
        });
        let add = blank_field(tr!(add_a_rule));
        self.field(ui, "add_rule", &add, |rule| LensEdit::AddRule {
            mark: mark.to_owned(),
            rule,
        });
        if let Some(derive) = &lens.derive {
            self.show_links(ui, derive, mark, known);
        }
    }

    fn show_rules(
        &mut self,
        ui: &mut Ui,
        rules: &[String],
        change: impl Fn(&str, Option<String>) -> LensEdit,
    ) {
        for rule in rules {
            ui.horizontal(|ui| {
                let field = Field {
                    saved: rule,
                    ..blank_field("")
                };
                self.field(ui, ("rule", rule), &field, |to| change(rule, Some(to)));
                let delete = ui.small_button("×").on_hover_text(tr!(delete_rule));
                if delete.clicked() {
                    self.edit(change(rule, None));
                }
            });
        }
    }

    fn show_links(&mut self, ui: &mut Ui, derive: &DeriveRule, mark: &str, known: &BTreeSet<&str>) {
        let from = format!(tr!(from_lens_fmt), source = derive.from);
        heading(ui, &from, self.theme);
        let linked = derive.map.iter().filter(|(_, linked)| *linked == mark);
        let source = self.lenses.dimension(&derive.from);
        let free: BTreeSet<&str> = source
            .map(DimensionDef::known_marks)
            .unwrap_or_default()
            .into_iter()
            .filter(|source| derive.mark_for(source).is_none())
            .collect();
        ui.horizontal_wrapped(|ui| {
            for (source, _) in linked {
                ui.menu_button(source, |ui| {
                    note(ui, tr!(move_link_to), self.theme);
                    let others = known.iter().filter(|other| **other != mark);
                    let mut to = None;
                    ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                        for other in others {
                            if ui.button(*other).clicked() {
                                to = Some(Some((*other).to_owned()));
                            }
                        }
                    });
                    ui.separator();
                    if ui.button(tr!(remove_link)).clicked() {
                        to = Some(None);
                    }
                    if let Some(mark) = to {
                        self.edit(LensEdit::Link {
                            source: source.clone(),
                            mark,
                        });
                        ui.close();
                    }
                });
            }
            let add = format!(tr!(add_link_fmt), source = derive.from);
            let add = MenuButton::new(add).config(stays_open());
            add.ui(ui, |ui| {
                let draft = &mut self.studio.link_draft;
                if let Some(source) = pick_mark(ui, &free, None, draft, false, str::to_owned) {
                    draft.clear();
                    self.edit(LensEdit::Link {
                        source,
                        mark: Some(mark.to_owned()),
                    });
                    ui.close();
                }
            });
        });
    }

    fn show_each(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.separator();
        heading(ui, tr!(each_folder_rules), self.theme);
        note(ui, tr!(each_folder_rules_hint), self.theme);
        let lens = self.lens;
        ui.push_id("each", |ui| {
            self.show_rules(ui, &lens.each, |rule, to| LensEdit::ChangeEach {
                rule: rule.to_owned(),
                to,
            });
            let add = blank_field(tr!(e_g_repos));
            self.field(ui, "add_each", &add, LensEdit::AddEach);
        });
    }
}

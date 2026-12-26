use crate::views::why::Why;
use anyhow::Result;
use egui::{Key, RichText, Ui};
use heft_core::HostId;
use heft_core::format::{collapse_home, expand_home};
use heft_lenses::{DimensionDef, LensConfig, LensEngine, MarkedPlace, RuleScope};
use heft_ui::{Theme, tr};
use std::sync::mpsc::Receiver;

const WIDTH: f32 = 340.0;
const WHY_HEIGHT: f32 = 150.0;
const MARKS_HEIGHT: f32 = 140.0;
const SCREEN_MARGIN: f32 = 60.0;

pub struct MarkEditor {
    pub dimension: String,
    pub patterns: Vec<String>,
    pub current: Option<String>,
    pub draft: String,
    pub note: Option<NoteDraft>,
    pub stage: EditorStage,
    pub anchor: Option<egui::Pos2>,
    pub host: HostId,
    pub home: String,
    pub host_label: Option<String>,
    pub only_here: bool,
    pub why: Reasons,
}

pub enum Reasons {
    NotAsked,
    Asked(Receiver<Why>),
    Known(Box<Why>),
}

impl Reasons {
    fn known(&mut self) -> Option<&Why> {
        if let Self::Asked(answer) = self
            && let Ok(why) = answer.try_recv()
        {
            *self = Self::Known(Box::new(why));
        }
        match self {
            Self::Known(why) => Some(why),
            Self::NotAsked | Self::Asked(_) => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditorStage {
    Asked,
    Opening,
    Open,
}

pub enum MarkEdit {
    Set { dimension: String, mark: String },
    Clear { dimension: String },
    FollowParent { dimension: String },
    Note { dimension: String },
}

pub struct NoteDraft {
    text: String,
    saved: String,
    is_for_every_host: bool,
    inherited: Option<(String, String)>,
}

impl NoteDraft {
    pub fn read(lenses: &LensEngine, dimension: &str, paths: &[String]) -> Option<Self> {
        let config = lenses.config();
        let dim = config.written_in(dimension)?;
        let own = |path: &String| {
            let is_shown = !lenses.note_is_for_others(&dim.dimension, path);
            dim.own_note(&lenses.place(path)).filter(|_| is_shown)
        };
        let first = own(paths.first()?);
        let is_shared = paths.iter().all(|path| own(path) == first);
        let saved = first.filter(|_| is_shared);
        let inherited = match paths {
            [path] if saved.is_none() => {
                let rows = lenses.explain_path(path).into_iter();
                let mut noted = rows.filter(|row| row.dimension == dim.dimension);
                noted.find_map(|row| Some((collapse_home(&row.note_at?, &config.home), row.note?)))
            }
            _ => None,
        };
        let is_for_every_host = saved
            .as_ref()
            .is_some_and(|(scope, _)| *scope == RuleScope::EveryHost);
        let saved = saved.map(|(_, text)| text).unwrap_or_default();
        Some(Self {
            text: saved.clone(),
            saved,
            is_for_every_host,
            inherited,
        })
    }

    pub fn changed(&self) -> Option<&str> {
        let text = self.text.trim();
        (text != self.saved.trim()).then_some(text)
    }

    pub fn to_keep(&self, scope: RuleScope) -> Option<&str> {
        let is_narrowed = self.is_for_every_host && scope == RuleScope::ThisHost;
        let kept = self.text.trim();
        self.changed()
            .or_else(|| (is_narrowed && !kept.is_empty()).then_some(kept))
    }

    fn show(&mut self, ui: &mut Ui, theme: &Theme) -> bool {
        let small = |text: String| RichText::new(text).size(11.0).color(theme.text_faint);
        if let Some((path, note)) = &self.inherited {
            let text = format!(tr!(note_inherited_fmt), path = path, note = note);
            ui.add(egui::Label::new(small(text)).wrap());
        }
        let field = ui.add(
            egui::TextEdit::multiline(&mut self.text)
                .hint_text(tr!(note_hint))
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .return_key(None),
        );
        let entered = field.has_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let can_save = self.changed().is_some();
        let save = ui.add_enabled(can_save, egui::Button::new(tr!(save_note)));
        can_save && (save.clicked() || entered)
    }
}

impl MarkEditor {
    pub fn scope(&self) -> RuleScope {
        if self.only_here {
            RuleScope::ThisHost
        } else {
            RuleScope::EveryHost
        }
    }

    pub fn place<'a>(&'a self, pattern: &'a str) -> MarkedPlace<'a> {
        MarkedPlace {
            pattern,
            host: &self.host,
            home: &self.home,
        }
    }

    pub fn with_note(
        &self,
        lenses: &LensConfig,
        dimension: &str,
        note: Option<&str>,
    ) -> Result<LensConfig> {
        let mut changed = lenses.clone();
        for pattern in &self.patterns {
            let place = self.place(pattern);
            let mut asked = changed.clone();
            asked.set_note_on(dimension, &place, self.scope(), note)?;
            let there = LensEngine::new(asked.clone())?.at(&self.host, &self.home)?;
            let path = expand_home(pattern, &self.home);
            if note.is_some() && there.note_is_for_others(dimension, &path) {
                changed.set_note_on(dimension, &place, RuleScope::ThisHost, note)?;
            } else {
                changed = asked;
            }
        }
        Ok(changed)
    }

    fn has_own_rule(&self, dim: &DimensionDef) -> bool {
        let mut patterns = self.patterns.iter();
        patterns.any(|pattern| dim.mark_scope(&self.place(pattern)).is_some())
    }

    pub fn show(&mut self, ui: &mut Ui, lenses: &LensConfig, theme: &Theme) -> Option<MarkEdit> {
        let height = ui.ctx().content_rect().height() - SCREEN_MARGIN;
        egui::ScrollArea::vertical()
            .id_salt("mark_editor")
            .max_height(height)
            .min_scrolled_height(height)
            .show(ui, |ui| self.show_parts(ui, lenses, theme))
            .inner
    }

    fn show_parts(&mut self, ui: &mut Ui, lenses: &LensConfig, theme: &Theme) -> Option<MarkEdit> {
        ui.set_width(WIDTH);
        let shown = lenses.dimension(&self.dimension)?;
        let follows = shown
            .derive
            .as_ref()
            .and_then(|rule| Some((rule, lenses.dimension(&rule.from)?)));
        let edited = follows.map_or(shown, |(_, source)| source);
        let small = |text: String| RichText::new(text).size(11.0).color(theme.text_faint);
        let heading = |text: &str| {
            RichText::new(text)
                .size(11.5)
                .strong()
                .color(theme.text_dim)
        };

        ui.label(RichText::new(&shown.dimension).strong().color(theme.text));
        if follows.is_some() {
            let text = format!(
                tr!(lens_follows_fmt),
                lens = shown.dimension,
                source = edited.dimension
            );
            ui.label(small(text));
        }
        let target = match self.patterns.as_slice() {
            [one] => one.clone(),
            many => format!(tr!(items_count_fmt), count = many.len()),
        };
        ui.add(egui::Label::new(small(target)).truncate());
        ui.separator();

        let set = |mark: &str| MarkEdit::Set {
            dimension: edited.dimension.clone(),
            mark: mark.to_owned(),
        };
        let mut edit = None;
        let only_here = self.only_here;
        let shows_note = self.note.is_none();
        if let Some(why) = self.why.known() {
            ui.label(heading(tr!(why_this_mark)));
            egui::ScrollArea::vertical()
                .id_salt("mark_editor_why")
                .max_height(WHY_HEIGHT)
                .show(ui, |ui| {
                    let left = egui::Layout::top_down(egui::Align::Min);
                    ui.with_layout(left, |ui| why.show(ui, shows_note, theme));
                });
            if let Some(dimension) = why.offer_parent(ui, theme) {
                edit = Some(MarkEdit::FollowParent { dimension });
            }
            ui.separator();
        } else if matches!(self.why, Reasons::Asked(_)) {
            ui.label(small(tr!(working_out_why).to_owned()));
            ui.separator();
        }

        let query = self.draft.trim().to_lowercase();
        let known = edited.known_marks();
        egui::ScrollArea::vertical()
            .id_salt("mark_editor_marks")
            .max_height(MARKS_HEIGHT)
            .show(ui, |ui| {
                for mark in known
                    .iter()
                    .filter(|mark| mark.to_lowercase().contains(&query))
                {
                    let result = follows.map(|(rule, _)| rule.map.get(*mark));
                    let label = match result.flatten() {
                        Some(result) => format!("{mark}  →  {result}"),
                        None => (*mark).to_owned(),
                    };
                    let is_current = self.current.as_deref()
                        == Some(result.flatten().map_or(mark, String::as_str))
                        && follows.is_none();
                    if ui.selectable_label(is_current, label).clicked() {
                        edit = Some(set(mark));
                    }
                }
            });
        if !known.is_empty() {
            ui.separator();
        }
        ui.horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.draft)
                    .hint_text(tr!(find_or_add_mark))
                    .desired_width(250.0),
            );
            if self.stage == EditorStage::Opening {
                field.request_focus();
                self.stage = EditorStage::Open;
            }
            let name = self.draft.trim();
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if (ui.button(tr!(add)).clicked() || entered) && !name.is_empty() {
                let same = known.iter().find(|mark| mark.eq_ignore_ascii_case(name));
                edit = Some(set(same.unwrap_or(&name)));
            }
        });
        if let Some(note) = &mut self.note {
            ui.separator();
            ui.label(heading(tr!(note)));
            if note.show(ui, theme) {
                edit = Some(MarkEdit::Note {
                    dimension: edited.dimension.clone(),
                });
            }
        }
        ui.separator();
        if let Some(label) = &self.host_label {
            let text = format!(tr!(only_on_host_fmt), host = label);
            ui.checkbox(&mut self.only_here, text)
                .on_hover_text(tr!(only_on_host_hint));
        }
        if let Some(why) = self.why.known() {
            ui.label(heading(tr!(what_a_mark_changes)));
            why.show_reach(ui, only_here, theme);
        }
        if self.has_own_rule(edited) && ui.button(tr!(remove_my_mark)).clicked() {
            edit = Some(MarkEdit::Clear {
                dimension: edited.dimension.clone(),
            });
        }
        edit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LENS: &str = "Decision";

    fn there() -> LensEngine {
        let box_id = HostId::ssh("box");
        let home = "/srv/me";
        let mut config = heft_lenses::starter_config(home);
        let place = |pattern| MarkedPlace {
            pattern,
            host: &box_id,
            home,
        };
        for (pattern, scope, mark) in [
            ("~/a", RuleScope::EveryHost, "Keep"),
            ("~/b", RuleScope::EveryHost, "Keep"),
            ("~/a", RuleScope::ThisHost, "Remove"),
        ] {
            let dim = config.dimension_mut(LENS).unwrap();
            dim.set_place(&place(pattern), scope, mark);
        }
        for (pattern, note) in [("~/a", "Rollback"), ("~/b", "Synced")] {
            config.set_note(LENS, pattern, Some(note)).unwrap();
        }
        let own = LensEngine::new(config).unwrap();
        own.at(&box_id, home).unwrap()
    }

    fn draft(lenses: &LensEngine, path: &str) -> NoteDraft {
        NoteDraft::read(lenses, LENS, &[path.to_owned()]).unwrap()
    }

    #[test]
    fn a_note_about_another_decision_is_neither_shown_nor_replaced() {
        let lenses = there();
        assert_eq!(draft(&lenses, "/srv/me/a").text, "");
        let editor = MarkEditor {
            dimension: LENS.into(),
            patterns: vec!["~/a".into()],
            current: None,
            draft: String::new(),
            note: None,
            stage: EditorStage::Open,
            anchor: None,
            host: HostId::ssh("box"),
            home: "/srv/me".into(),
            host_label: None,
            only_here: false,
            why: Reasons::NotAsked,
        };
        let config = editor.with_note(lenses.config(), LENS, Some("Old"));
        let config = config.unwrap();
        let notes = &config.dimension(LENS).unwrap().notes;
        assert_eq!(notes["~/a"], "Rollback");
        assert_eq!(notes["box:~/a"], "Old");
    }

    #[test]
    fn a_mark_for_one_host_takes_the_note_it_was_shown_with() {
        let note = draft(&there(), "/srv/me/b");
        assert_eq!((note.changed(), note.text.as_str()), (None, "Synced"));
        assert_eq!(note.to_keep(RuleScope::EveryHost), None);
        assert_eq!(note.to_keep(RuleScope::ThisHost), Some("Synced"));
    }
}

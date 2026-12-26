use egui::{Key, RichText, Ui};
use heft_core::format::{collapse_home, expand_home};
use heft_lenses::{DimensionDef, LensConfig, LensEngine};
use heft_ui::{Theme, tr};

const WIDTH: f32 = 230.0;

pub struct MarkEditor {
    pub dimension: String,
    pub patterns: Vec<String>,
    pub current: Option<String>,
    pub draft: String,
    pub note: Option<NoteDraft>,
    pub stage: EditorStage,
    pub anchor: Option<egui::Pos2>,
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
    Note { dimension: String },
}

pub struct NoteDraft {
    text: String,
    saved: String,
    inherited: Option<(String, String)>,
}

impl NoteDraft {
    pub fn read(lenses: &LensEngine, dimension: &str, paths: &[String]) -> Option<Self> {
        let config = lenses.config();
        let dim = config.written_in(dimension)?;
        let notes = dim.own_notes(&config.home);
        let own = |path: &String| {
            notes
                .get(&collapse_home(path, &config.home))
                .map_or("", String::as_str)
        };
        let first = own(paths.first()?);
        let is_shared = paths.iter().all(|path| own(path) == first);
        let saved = if is_shared { first } else { "" };
        let inherited = match paths {
            [path] if saved.is_empty() => {
                let rows = lenses.explain_path(path).into_iter();
                let mut noted = rows.filter(|row| row.dimension == dim.dimension);
                noted.find_map(|row| Some((collapse_home(&row.note_at?, &config.home), row.note?)))
            }
            _ => None,
        };
        Some(Self {
            text: saved.to_owned(),
            saved: saved.to_owned(),
            inherited,
        })
    }

    pub fn changed(&self) -> Option<&str> {
        let text = self.text.trim();
        (text != self.saved.trim()).then_some(text)
    }

    fn show(&mut self, ui: &mut Ui, theme: &Theme) -> bool {
        let small = |text: String| RichText::new(text).size(11.0).color(theme.text_faint);
        ui.set_max_width(WIDTH);
        ui.label(small(tr!(note).to_owned()));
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

pub fn has_own_rule(dim: &DimensionDef, patterns: &[String], home: &str) -> bool {
    patterns
        .iter()
        .any(|pattern| dim.names_path(&expand_home(pattern, home), home))
}

impl MarkEditor {
    pub fn show(&mut self, ui: &mut Ui, lenses: &LensConfig, theme: &Theme) -> Option<MarkEdit> {
        ui.set_min_width(WIDTH);
        let shown = lenses.dimension(&self.dimension)?;
        let follows = shown
            .derive
            .as_ref()
            .and_then(|rule| Some((rule, lenses.dimension(&rule.from)?)));
        let edited = follows.map_or(shown, |(_, source)| source);
        let small = |text: String| RichText::new(text).size(11.0).color(theme.text_faint);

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
        let query = self.draft.trim().to_lowercase();
        let known = edited.known_marks();
        egui::ScrollArea::vertical()
            .max_height(280.0)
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
        ui.separator();
        ui.horizontal(|ui| {
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.draft)
                    .hint_text(tr!(find_or_add_mark))
                    .desired_width(150.0),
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
        if has_own_rule(edited, &self.patterns, &lenses.home)
            && ui.button(tr!(remove_my_mark)).clicked()
        {
            edit = Some(MarkEdit::Clear {
                dimension: edited.dimension.clone(),
            });
        }
        if let Some(note) = &mut self.note {
            ui.separator();
            if note.show(ui, theme) {
                edit = Some(MarkEdit::Note {
                    dimension: edited.dimension.clone(),
                });
            }
        }
        edit
    }
}

use crate::process_rows::rule_for;
use egui::{Key, RichText, Ui};
use heft_core::format::{collapse_home, expand_home};
use heft_core::resources::ProcessInfo;
use heft_core::{HostId, Resource};
use heft_lenses::{DimensionDef, LensConfig, LensEngine};
use heft_ui::{Theme, tr};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub enum MarkTarget {
    Paths(Vec<String>),
    Process(Box<ProcessInfo>, Resource),
}

impl MarkTarget {
    pub fn marks(&self, engine: &LensEngine) -> Vec<BTreeMap<String, String>> {
        match self {
            Self::Paths(paths) => paths
                .iter()
                .map(|path| engine.classify_path(path))
                .collect(),
            Self::Process(process, resource) => vec![engine.classify_process(process, *resource)],
        }
    }

    fn paths(&self) -> Vec<String> {
        match self {
            Self::Paths(paths) => paths.clone(),
            Self::Process(process, _) => vec![rule_for(process)],
        }
    }
}

pub struct MarkEditor {
    pub host_id: HostId,
    pub target: MarkTarget,
    pub dimension: String,
    pub paths: Vec<String>,
    pub rules: Vec<String>,
    pub marks: BTreeMap<String, String>,
    pub draft: String,
    pub is_refused: bool,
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
    Set {
        dimension: String,
        mark: String,
    },
    Clear {
        dimension: String,
    },
    Follow {
        dimension: String,
        source: String,
        mark: Option<String>,
    },
}

fn has_own_rule(dim: &DimensionDef, paths: &[String], home: &str) -> bool {
    paths
        .iter()
        .any(|path| dim.names_path(&expand_home(path, home), home))
}

fn same_name(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    format!("**/{name}")
}

impl MarkEditor {
    pub fn new(
        host_id: HostId,
        dimension: String,
        target: MarkTarget,
        engine: &LensEngine,
    ) -> Self {
        let home = &engine.config().home;
        let paths = target.paths();
        let paths: Vec<String> = paths.iter().map(|path| collapse_home(path, home)).collect();
        let marks = match target.marks(engine).as_mut_slice() {
            [one] => std::mem::take(one),
            _ => BTreeMap::new(),
        };
        Self {
            host_id,
            target,
            dimension,
            rules: paths.clone(),
            paths,
            marks,
            draft: String::new(),
            is_refused: false,
            stage: EditorStage::Asked,
            anchor: None,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, lenses: &LensConfig, theme: &Theme) -> Option<MarkEdit> {
        ui.set_width(280.0);
        let shown = lenses.dimension(&self.dimension)?;
        let follows = shown
            .derive
            .as_ref()
            .and_then(|rule| Some((rule, lenses.dimension(&rule.from)?)));
        ui.label(RichText::new(&shown.dimension).strong().color(theme.text));
        if let Some((rule, source)) = follows
            && let Some(mark) = self.marks.get(&source.dimension).cloned()
        {
            let is_mapped = rule.mark_for(&mark).is_some();
            return self.show_follow(ui, shown, source, mark, is_mapped, theme);
        }

        let edited = follows.map_or(shown, |(_, source)| source);
        if follows.is_some() {
            let text = format!(
                tr!(lens_follows_fmt),
                lens = shown.dimension,
                source = edited.dimension
            );
            ui.label(RichText::new(text).size(11.0).color(theme.text_faint));
        }
        self.show_rule(ui, theme);
        ui.separator();
        let current = self.marks.get(&edited.dimension).cloned();
        let label = |mark: &str| match follows.and_then(|(rule, _)| rule.mark_for(mark)) {
            Some(result) => format!("{mark}  →  {result}"),
            None => mark.to_owned(),
        };
        let known = edited.known_marks();
        let picked = self.pick(ui, &known, current.as_deref(), label);
        let mut edit = picked.map(|mark| MarkEdit::Set {
            dimension: edited.dimension.clone(),
            mark,
        });
        if has_own_rule(edited, &self.paths, &lenses.home)
            && ui.button(tr!(remove_my_mark)).clicked()
        {
            edit = Some(MarkEdit::Clear {
                dimension: edited.dimension.clone(),
            });
        }
        edit
    }

    fn show_follow(
        &mut self,
        ui: &mut Ui,
        shown: &DimensionDef,
        source: &DimensionDef,
        from: String,
        is_mapped: bool,
        theme: &Theme,
    ) -> Option<MarkEdit> {
        let text = format!(
            tr!(lens_changes_all_fmt),
            source = source.dimension,
            mark = from
        );
        ui.label(RichText::new(text).size(11.0).color(theme.text_dim));
        ui.separator();
        let current = self.marks.get(&shown.dimension).cloned();
        let known = shown.known_marks();
        let picked = self.pick(ui, &known, current.as_deref(), str::to_owned);
        let removed = is_mapped && ui.button(tr!(remove_mark)).clicked();
        let other = format!(
            tr!(change_source_fmt),
            source = source.dimension,
            mark = from
        );
        if ui.button(other).clicked() {
            self.dimension.clone_from(&source.dimension);
            self.draft.clear();
        }
        (picked.is_some() || removed).then(|| MarkEdit::Follow {
            dimension: shown.dimension.clone(),
            source: from,
            mark: picked,
        })
    }

    fn show_rule(&mut self, ui: &mut Ui, theme: &Theme) {
        let names: Vec<String> = self.paths.iter().map(|path| same_name(path)).collect();
        ui.horizontal(|ui| {
            for (rules, label) in [
                (&self.paths, tr!(rule_this_path)),
                (&names, tr!(rule_same_name)),
            ] {
                if ui.selectable_label(self.rules == *rules, label).clicked() {
                    self.rules.clone_from(rules);
                    self.is_refused = false;
                }
            }
        });
        if let [rule] = self.rules.as_mut_slice() {
            let field = egui::TextEdit::singleline(rule)
                .font(egui::TextStyle::Monospace)
                .align(egui::Align2::LEFT_CENTER);
            if ui.add(field.desired_width(f32::INFINITY)).changed() {
                self.is_refused = false;
            }
        } else {
            let count = format!(tr!(items_count_fmt), count = self.paths.len());
            ui.label(RichText::new(count).size(11.0).color(theme.text_faint));
        }
        if self.is_refused {
            let text = RichText::new(tr!(rule_misses_item)).size(11.0);
            ui.label(text.color(theme.warn));
        }
    }

    fn pick(
        &mut self,
        ui: &mut Ui,
        known: &BTreeSet<&str>,
        current: Option<&str>,
        label: impl Fn(&str) -> String,
    ) -> Option<String> {
        let is_opening = self.stage == EditorStage::Opening;
        if is_opening {
            self.stage = EditorStage::Open;
        }
        pick_mark(ui, known, current, &mut self.draft, is_opening, label)
    }
}

pub fn pick_mark(
    ui: &mut Ui,
    known: &BTreeSet<&str>,
    current: Option<&str>,
    draft: &mut String,
    takes_focus: bool,
    label: impl Fn(&str) -> String,
) -> Option<String> {
    let mut picked = None;
    let query = draft.trim().to_lowercase();
    egui::ScrollArea::vertical()
        .max_height(280.0)
        .show(ui, |ui| {
            for mark in known
                .iter()
                .filter(|mark| mark.to_lowercase().contains(&query))
            {
                let is_current = current == Some(*mark);
                if ui.selectable_label(is_current, label(mark)).clicked() {
                    picked = Some((*mark).to_owned());
                }
            }
        });
    ui.separator();
    ui.horizontal(|ui| {
        let field = ui.add(
            egui::TextEdit::singleline(draft)
                .hint_text(tr!(find_or_add_mark))
                .align(egui::Align2::LEFT_CENTER)
                .desired_width(180.0),
        );
        if takes_focus {
            field.request_focus();
        }
        let name = draft.trim();
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if (ui.button(tr!(add)).clicked() || entered) && !name.is_empty() {
            let same = known.iter().find(|mark| mark.eq_ignore_ascii_case(name));
            picked = Some((*same.unwrap_or(&name)).to_owned());
        }
    });
    picked
}

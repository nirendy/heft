use super::HeftApp;
use crate::settings::{Place, Places, save_settings};
use crate::views::browse::FolderPlace;
use heft_core::{HostId, format::normalize_path};
use heft_ui::tr;
use std::collections::BTreeSet;

pub(super) struct Editor {
    host: HostId,
    defaults: Vec<FolderPlace>,
    draft: Places,
    input: String,
}

impl Places {
    fn discover(&mut self, defaults: &[FolderPlace]) {
        for folder in defaults {
            if !self.entries.iter().any(|row| row.path == folder.path) {
                self.entries.push(Place {
                    path: folder.path.clone(),
                    label: String::new(),
                    custom: false,
                    hidden: false,
                });
            }
        }
    }

    pub(super) fn visible(&self, defaults: &[FolderPlace]) -> Vec<FolderPlace> {
        let mut merged = self.clone();
        merged.discover(defaults);
        merged
            .entries
            .iter()
            .filter(|row| !row.hidden)
            .filter_map(|row| {
                let auto = defaults.iter().find(|d| d.path == row.path);
                if !row.custom && auto.is_none() {
                    return None;
                }
                let label = if row.label.trim().is_empty() {
                    auto.map(|d| d.label.clone())
                        .unwrap_or_else(|| short_name(&row.path))
                } else {
                    row.label.clone()
                };
                Some(FolderPlace {
                    path: row.path.clone(),
                    label,
                })
            })
            .collect()
    }

    fn valid(&self) -> bool {
        let mut paths = BTreeSet::new();
        self.entries
            .iter()
            .all(|row| valid_place(&row.path) && paths.insert(normalize_path(&row.path)))
    }

    fn add(&mut self, input: &str) -> bool {
        let path = input;
        if !valid_place(path) {
            return false;
        }
        let path = normalize_path(path);
        if self
            .entries
            .iter()
            .any(|row| normalize_path(&row.path) == path)
        {
            return false;
        }
        self.entries.push(Place {
            path,
            label: String::new(),
            custom: true,
            hidden: false,
        });
        true
    }
}

fn valid_place(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains(['\0', '\r', '\n'])
        && !path.split('/').any(|part| matches!(part, "." | ".."))
}

fn short_name(path: &str) -> String {
    path.rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_owned()
}

impl HeftApp {
    pub(super) fn edit_places(&mut self, host: HostId) {
        let defaults = self.places(&host);
        let mut draft = self.settings.places.get(&host).cloned().unwrap_or_default();
        draft.discover(&defaults);
        let input = self.browsed_folder(&host);
        self.place_editor = Some(Editor {
            host,
            defaults,
            draft,
            input,
        });
    }

    pub(super) fn render_places_editor(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.place_editor.take() else {
            return;
        };
        let mut save = false;
        let result = egui::Modal::new(egui::Id::unique("edit_places")).show(ctx, |ui| {
            ui.set_width(570.0);
            ui.heading(format!("{} · {}", tr!(edit_places), editor.host));
            ui.label(tr!(places_help));
            let places = &mut editor.draft;
            let mut show = !places.hide_volumes;
            if ui.checkbox(&mut show, tr!(show_volumes)).changed() {
                places.hide_volumes = !show;
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(ui.ctx().content_rect().height() * 0.48)
                .show(ui, |ui| {
                    let count = places.entries.len();
                    let mut change = None;
                    for (index, row) in places.entries.iter_mut().enumerate() {
                        ui.push_id(index, |ui| {
                            ui.horizontal(|ui| {
                                let mut visible = !row.hidden;
                                if ui.checkbox(&mut visible, tr!(place_show)).changed() {
                                    row.hidden = !visible;
                                }
                                let label = editor
                                    .defaults
                                    .iter()
                                    .find(|d| d.path == row.path)
                                    .map(|d| d.label.clone())
                                    .unwrap_or_else(|| short_name(&row.path));
                                ui.add(
                                    egui::TextEdit::singleline(&mut row.label)
                                        .hint_text(label)
                                        .desired_width(190.0),
                                );
                                if ui.add_enabled(index > 0, egui::Button::new("↑")).clicked() {
                                    change = Some((index, Some(index - 1)));
                                }
                                if ui
                                    .add_enabled(index + 1 < count, egui::Button::new("↓"))
                                    .clicked()
                                {
                                    change = Some((index, Some(index + 1)));
                                }
                                if row.custom && ui.button(tr!(remove_place)).clicked() {
                                    change = Some((index, None));
                                }
                            });
                            if row.custom {
                                ui.add(
                                    egui::TextEdit::singleline(&mut row.path)
                                        .desired_width(f32::INFINITY),
                                );
                            } else {
                                ui.monospace(&row.path);
                            }
                            ui.separator();
                        });
                    }
                    if let Some((from, to)) = change {
                        if let Some(to) = to {
                            places.entries.swap(from, to);
                        } else {
                            places.entries.remove(from);
                        }
                    }
                });
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut editor.input)
                        .hint_text(tr!(place_path))
                        .desired_width(375.0),
                );
                let available = valid_place(&editor.input)
                    && !places
                        .entries
                        .iter()
                        .any(|row| normalize_path(&row.path) == normalize_path(&editor.input));
                if ui
                    .add_enabled(available, egui::Button::new(tr!(add_place)))
                    .clicked()
                    && places.add(&editor.input)
                {
                    editor.input.clear();
                }
            });
            if !places.valid() {
                ui.label(tr!(place_invalid));
            }
            ui.horizontal(|ui| {
                save = ui
                    .add_enabled(places.valid(), egui::Button::new(tr!(save_places)))
                    .clicked();
                if ui.button(tr!(restore_places)).clicked() {
                    *places = Places::default();
                    places.discover(&editor.defaults);
                }
                if ui.button(tr!(cancel)).clicked() {
                    ui.close();
                }
            });
        });
        if save {
            for row in &mut editor.draft.entries {
                row.path = normalize_path(&row.path);
            }
            let mut settings = self.settings.clone();
            settings
                .places
                .insert(editor.host.clone(), editor.draft.clone());
            match save_settings(&self.settings_path, &settings) {
                Ok(()) => {
                    self.settings = settings;
                    self.places = None;
                }
                Err(error) => {
                    self.push_toast(format!(tr!(failed_saving_settings_fmt), err = error), true);
                    self.place_editor = Some(editor);
                }
            }
        } else if !result.should_close() {
            self.place_editor = Some(editor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{AppSettings, load_settings};
    #[test]
    fn places_save_per_host_and_keep_new_defaults_and_missing_shortcuts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.yaml");
        let defaults = [
            FolderPlace {
                path: "/home".into(),
                label: "Home".into(),
            },
            FolderPlace {
                path: "/new".into(),
                label: "New".into(),
            },
        ];
        let mut draft = Places::default();
        draft.discover(&defaults[..1]);
        draft.entries[0].hidden = true;
        let absent = dir.path().join("missing");
        assert!(draft.add(absent.to_str().unwrap()));
        assert!(!draft.add(absent.to_str().unwrap()));
        assert!(!draft.add("/../bad"));
        draft.entries[1].label = "Review".into();
        draft.entries.swap(0, 1);
        let mut settings = AppSettings::default();
        settings.places.insert(HostId::LOCAL, draft);
        save_settings(&file, &settings).unwrap();
        let loaded = load_settings(&file);
        assert!(!loaded.places.contains_key(&HostId::ssh("test")));
        let prefs = &loaded.places[&HostId::LOCAL];
        let visible = prefs.visible(&defaults);
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[0].label, "Review");
        assert_eq!(visible[0].path, absent.to_str().unwrap());
        assert_eq!(visible[1].path, "/new");
        assert!(!absent.exists());
    }
}

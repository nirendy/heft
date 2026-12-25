use egui::Ui;
use heft_core::format::collapse_home;
use heft_lenses::{LensConfig, ResourceKind};
use heft_ui::tr;
use std::collections::BTreeMap;

pub enum PathCommand {
    ShowInFiles(String),
    ShowContents(String),
    Open(String),
    Reveal(String),
    ShowOnly {
        dimension: String,
        mark: String,
    },
    Mark {
        dimension: String,
        mark: String,
        paths: Vec<String>,
    },
    Stage,
    Trash,
}

pub struct PathMenu<'a> {
    pub paths: &'a [String],
    pub marks: &'a BTreeMap<String, String>,
    pub lenses: &'a LensConfig,
    pub is_local: bool,
    pub is_app: bool,
    pub in_files: bool,
}

fn choice(ui: &mut Ui, label: &str) -> bool {
    let chosen = ui.button(label).clicked();
    if chosen {
        ui.close();
    }
    chosen
}

impl PathMenu<'_> {
    pub fn show(&self, ui: &mut Ui) -> Option<PathCommand> {
        let first = self.paths.first()?;
        let mut command = None;
        if self.is_local {
            if !self.in_files && choice(ui, tr!(show_in_files)) {
                command = Some(PathCommand::ShowInFiles(first.clone()));
            }
            if self.paths.len() == 1 {
                if choice(ui, tr!(open_item)) {
                    command = Some(PathCommand::Open(first.clone()));
                }
                if self.is_app && self.in_files && choice(ui, tr!(show_contents)) {
                    command = Some(PathCommand::ShowContents(first.clone()));
                }
                if choice(ui, tr!(reveal_in_finder)) {
                    command = Some(PathCommand::Reveal(first.clone()));
                }
            }
        }
        let copy = if self.paths.len() == 1 {
            tr!(copy_path)
        } else {
            tr!(copy_paths)
        };
        if choice(ui, copy) {
            ui.ctx().copy_text(self.paths.join("\n"));
        }

        ui.separator();
        if self.in_files && !self.marks.is_empty() {
            ui.menu_button(tr!(show_only), |ui| {
                for (dimension, mark) in self.marks {
                    if choice(ui, &format!("{dimension}: {mark}")) {
                        command = Some(PathCommand::ShowOnly {
                            dimension: dimension.clone(),
                            mark: mark.clone(),
                        });
                    }
                }
            });
        }
        if self.is_local {
            ui.menu_button(tr!(mark_as), |ui| {
                if let Some(chosen) = self.mark_choices(ui) {
                    command = Some(chosen);
                }
            });
            ui.separator();
            if choice(ui, tr!(stage_for_cleanup)) {
                command = Some(PathCommand::Stage);
            }
            if self.in_files && choice(ui, tr!(move_to_trash)) {
                command = Some(PathCommand::Trash);
            }
        }
        command
    }

    fn mark_choices(&self, ui: &mut Ui) -> Option<PathCommand> {
        let mut command = None;
        let settable = self
            .lenses
            .dimensions
            .iter()
            .filter(|dim| dim.applies_to(ResourceKind::Disk) && !dim.marks.is_empty());
        for dim in settable {
            ui.menu_button(&dim.dimension, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for mark in dim.marks.keys() {
                            let current = self.marks.get(&dim.dimension) == Some(mark);
                            if ui.selectable_label(current, mark).clicked() {
                                ui.close();
                                command = Some(PathCommand::Mark {
                                    dimension: dim.dimension.clone(),
                                    mark: mark.clone(),
                                    paths: self
                                        .paths
                                        .iter()
                                        .map(|path| collapse_home(path, &self.lenses.home))
                                        .collect(),
                                });
                            }
                        }
                    });
            });
        }
        command
    }
}

use egui::Ui;
use heft_core::Resource;
use heft_lenses::LensConfig;
use heft_ui::tr;
use std::collections::BTreeMap;

pub enum PathCommand {
    ShowInBrowse(String),
    ShowContents(String),
    Open(String),
    Reveal(String),
    ReviewVersions(String),
    RefreshFolder(String),
    ShowOnly {
        dimension: String,
        mark: String,
    },
    EditMark {
        dimension: String,
        paths: Vec<String>,
    },
    Stage,
    Trash,
    NewFolder,
    Rename,
    CopyTo,
    MoveTo,
}

pub struct PathMenu<'a> {
    pub paths: &'a [String],
    pub marks: &'a BTreeMap<String, String>,
    pub lenses: &'a LensConfig,
    pub is_local: bool,
    pub is_app: bool,
    pub is_folder: bool,
    pub live_directory: bool,
    pub in_browse: bool,
    pub can_change: bool,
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
        if !self.in_browse && choice(ui, tr!(show_in_browse)) {
            command = Some(PathCommand::ShowInBrowse(first.clone()));
        }
        if self.paths.len() == 1 {
            if (self.is_local || self.is_folder) && choice(ui, tr!(open_item)) {
                command = Some(PathCommand::Open(first.clone()));
            }
            if self.is_app && self.in_browse && choice(ui, tr!(show_contents)) {
                command = Some(PathCommand::ShowContents(first.clone()));
            }
            if self.in_browse && self.is_folder && choice(ui, tr!(refresh_folder)) {
                command = Some(PathCommand::RefreshFolder(first.clone()));
            }
            if self.is_local && self.live_directory && choice(ui, tr!(review_versions)) {
                command = Some(PathCommand::ReviewVersions(first.clone()));
            }
            let reveal = if cfg!(target_os = "macos") {
                tr!(reveal_in_finder)
            } else {
                tr!(reveal_in_file_manager)
            };
            if self.is_local && choice(ui, reveal) {
                command = Some(PathCommand::Reveal(first.clone()));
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

        if self.can_change {
            ui.separator();
            if self.paths.len() == 1 && choice(ui, tr!(rename_item)) {
                command = Some(PathCommand::Rename);
            }
            if choice(ui, tr!(copy_to)) {
                command = Some(PathCommand::CopyTo);
            }
            if choice(ui, tr!(move_to)) {
                command = Some(PathCommand::MoveTo);
            }
        }

        ui.separator();
        if self.in_browse && !self.marks.is_empty() {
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
        ui.menu_button(tr!(mark_as), |ui| {
            for dim in self.lenses.dimensions_for(Resource::Disk) {
                if choice(ui, &format!("{}…", dim.dimension)) {
                    command = Some(PathCommand::EditMark {
                        dimension: dim.dimension.clone(),
                        paths: self.paths.to_vec(),
                    });
                }
            }
        });
        if self.is_local {
            ui.separator();
            if choice(ui, tr!(stage_for_cleanup)) {
                command = Some(PathCommand::Stage);
            }
            if self.in_browse && choice(ui, tr!(move_to_trash)) {
                command = Some(PathCommand::Trash);
            }
        }
        command
    }
}

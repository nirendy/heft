use egui::{Response, Ui};
use heft_core::Resource;
use heft_lenses::LensConfig;
use heft_ui::tr;
use std::collections::BTreeMap;

pub enum PathCommand {
    ShowInBrowse(String),
    ShowContents(String),
    Open(String),
    Reveal(String),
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    Absent,
    Refused(String),
    Offered,
}

impl Removal {
    pub fn new(is_possible: bool, refusal: impl FnOnce() -> Option<String>) -> Self {
        if !is_possible {
            return Self::Absent;
        }
        refusal().map_or(Self::Offered, Self::Refused)
    }

    pub fn show(&self, ui: &mut Ui, button: impl FnOnce(&mut Ui) -> Response) -> bool {
        let is_offered = *self == Self::Offered;
        let response = ui.add_enabled_ui(is_offered, button).inner;
        match self {
            Self::Refused(reason) => response.on_disabled_hover_text(reason).clicked(),
            Self::Offered | Self::Absent => response.clicked(),
        }
    }
}

pub struct PathMenu<'a> {
    pub paths: &'a [String],
    pub marks: &'a BTreeMap<String, String>,
    pub lenses: &'a LensConfig,
    pub is_local: bool,
    pub is_app: bool,
    pub is_folder: bool,
    pub in_browse: bool,
    pub removal: &'a Removal,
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
        if *self.removal != Removal::Absent {
            ui.separator();
            let removal = |ui: &mut Ui, label: &str| {
                let chosen = self.removal.show(ui, |ui| ui.button(label));
                if chosen {
                    ui.close();
                }
                chosen
            };
            if removal(ui, tr!(collect_for_cleanup)) {
                command = Some(PathCommand::Stage);
            }
            if self.in_browse && removal(ui, tr!(move_to_trash)) {
                command = Some(PathCommand::Trash);
            }
        }
        command
    }
}

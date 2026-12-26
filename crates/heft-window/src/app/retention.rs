use super::HeftApp;
use crate::settings::save_settings;
use egui::{Context, Ui};
use heft_application::{VersionDecision, VersionPreview};
use heft_core::HostId;
use heft_ui::tr;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub(super) struct Review {
    folder: String,
    pins: BTreeSet<String>,
    pending: Receiver<std::io::Result<VersionPreview>>,
    preview: Option<VersionPreview>,
}

impl HeftApp {
    pub(super) fn review_versions(&mut self, folder: String) {
        let pins = self
            .settings
            .keep_latest
            .get(&folder)
            .cloned()
            .unwrap_or_default();
        let lenses = self.lenses_for(&HostId::LOCAL).clone();
        let (tx, pending) = mpsc::channel();
        let path = folder.clone();
        std::thread::spawn(move || {
            let _ = tx.send(VersionPreview::read_local(Path::new(&path), &lenses));
        });
        self.version_review = Some(Review {
            folder,
            pins,
            pending,
            preview: None,
        });
    }

    pub(super) fn render_version_review(&mut self, ctx: &Context) {
        let Some(mut review) = self.version_review.take() else {
            return;
        };
        if review.preview.is_none() {
            match review.pending.try_recv() {
                Ok(Ok(preview)) => review.preview = Some(preview),
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(50))
                }
                Ok(Err(error)) => {
                    self.push_toast(format!(tr!(version_read_error), error), true);
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    self.push_toast(
                        format!(tr!(version_read_error), std::io::ErrorKind::Interrupted),
                        true,
                    );
                    return;
                }
            }
        }
        let saved = self.settings.keep_latest.contains_key(&review.folder);
        let dialog = egui::Modal::new(egui::Id::unique("version_retention")).show(ctx, |ui| {
            ui.set_width(530.0);
            ui.heading(tr!(version_preview));
            ui.monospace(&review.folder);
            ui.label(tr!(version_scope));
            ui.strong(tr!(version_warning));
            if let Some(preview) = &review.preview {
                render_rows(ui, preview, &mut review.pins);
            } else {
                ui.spinner();
            }
            ui.separator();
            ui.horizontal(|ui| {
                let ready = review
                    .preview
                    .as_ref()
                    .is_some_and(VersionPreview::comparable);
                if ui
                    .add_enabled(ready, egui::Button::new(tr!(version_save)))
                    .clicked()
                {
                    return Some(true);
                }
                if saved && ui.button(tr!(version_remove)).clicked() {
                    return Some(false);
                }
                if ui.button(tr!(cancel)).clicked() {
                    ui.close();
                }
                None
            })
            .inner
        });
        if let Some(save) = dialog.inner {
            let mut settings = self.settings.clone();
            if save {
                settings
                    .keep_latest
                    .insert(review.folder.clone(), review.pins.clone());
            } else {
                settings.keep_latest.remove(&review.folder);
            }
            if let Err(error) = save_settings(&self.settings_path, &settings) {
                self.push_toast(format!(tr!(failed_saving_settings_fmt), err = error), true);
                self.version_review = Some(review);
                return;
            }
            self.settings = settings;
            if save {
                self.push_toast(tr!(version_saved).to_owned(), false);
            }
        } else if !dialog.should_close() {
            self.version_review = Some(review);
        }
    }
}

fn render_rows(ui: &mut Ui, preview: &VersionPreview, pins: &mut BTreeSet<String>) {
    if !preview.comparable() {
        ui.label(tr!(version_format));
    }
    ui.separator();
    egui::ScrollArea::vertical()
        .max_height(300.0)
        .show(ui, |ui| {
            for row in preview.rows() {
                ui.horizontal_wrapped(|ui| {
                    let mut decision = row.decision(pins);
                    let mut pinned = decision == VersionDecision::Pinned;
                    if ui.checkbox(&mut pinned, tr!(version_pin)).changed() {
                        if pinned {
                            pins.insert(row.name.to_owned());
                        } else {
                            pins.remove(row.name);
                        }
                        decision = row.decision(pins);
                    }
                    ui.monospace(row.name);
                    if row.highest && decision != VersionDecision::Latest {
                        ui.label(tr!(version_latest));
                    }
                    ui.label(match decision {
                        VersionDecision::Latest => tr!(version_latest),
                        VersionDecision::Protected => tr!(version_protected),
                        VersionDecision::Pinned => tr!(version_pinned),
                        VersionDecision::Uncertain => tr!(version_uncertain),
                        VersionDecision::Candidate => tr!(version_candidate),
                    });
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton};
    use heft_lenses::{LensEngine, starter_config};

    #[test]
    fn pinning_a_candidate_updates_the_preview_without_touching_the_folder() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let folder = home.join("versions");
        for name in ["0.1.14", "0.1.15"] {
            std::fs::create_dir_all(folder.join(name)).unwrap();
        }
        let engine = LensEngine::new(starter_config(home.to_str().unwrap())).unwrap();
        let preview = VersionPreview::read_local(&folder, &engine).unwrap();
        let ctx = Context::default();
        let mut pins = BTreeSet::new();
        let mut frame = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    render_rows(ui, &preview, &mut pins);
                },
            );
            output.textures_delta.clear();
            output
                .shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    egui::Shape::Text(t) => {
                        Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let before = frame(vec![]);
        let center = |label: &str| before.iter().find(|(text, _)| text == label).unwrap().1;
        let pos = egui::pos2(center(tr!(version_pin)).x, center(tr!(version_candidate)).y);
        let press = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let after = frame(vec![Event::PointerMoved(pos), press(true), press(false)]);
        assert!(after.iter().any(|(text, _)| text == tr!(version_pinned)));
        assert_eq!(pins, BTreeSet::from(["0.1.14".into()]));
        assert_eq!(std::fs::read_dir(folder).unwrap().count(), 2);
    }
}

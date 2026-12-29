use super::*;
use anyhow::{Context, Result, ensure};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};

struct Revision {
    bytes: Arc<[u8]>,
    engine: LensEngine,
}

impl Revision {
    fn read(bytes: Arc<[u8]>) -> Result<Self> {
        let engine = LensEngine::from_yaml(&bytes)?;
        Ok(Self { bytes, engine })
    }
}

pub(super) struct LensFile {
    pub(super) path: PathBuf,
    base: Option<Arc<[u8]>>,
    pending: Option<Result<Revision>>,
    updates: Receiver<Result<Revision>>,
    _stop: Sender<()>,
    ctx: egui::Context,
}

impl LensFile {
    pub(super) fn open(path: PathBuf, home: &str, ctx: egui::Context) -> (Self, LensEngine) {
        let loaded =
            heft_lenses::read_or_create(&path, home).and_then(|bytes| Revision::read(bytes.into()));
        let (base, engine) = match loaded {
            Ok(rev) => (Some(rev.bytes), rev.engine),
            Err(_) => (None, LensEngine::new(starter_config(home)).unwrap()),
        };
        (Self::watch(path, base, ctx), engine)
    }

    fn watch(path: PathBuf, base: Option<Arc<[u8]>>, ctx: egui::Context) -> Self {
        let (tx, updates) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let file = path.clone();
        let wake = ctx.clone();
        let mut last = base.clone();
        std::thread::spawn(move || {
            let mut read_error = None;
            loop {
                let change = match std::fs::read(&file) {
                    Ok(bytes) if last.as_deref() == Some(&bytes) => None,
                    Ok(bytes) => {
                        read_error = None;
                        let bytes: Arc<[u8]> = bytes.into();
                        last = Some(bytes.clone());
                        Some(Revision::read(bytes))
                    }
                    Err(err) if read_error == Some(err.kind()) => None,
                    Err(err) => {
                        read_error = Some(err.kind());
                        last = None;
                        Some(Err(err.into()))
                    }
                };
                if let Some(change) = change {
                    if tx.send(change).is_err() {
                        break;
                    }
                    wake.request_repaint();
                }
                if !matches!(
                    stopped.recv_timeout(Duration::from_millis(400)),
                    Err(RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
        Self {
            path,
            base,
            pending: None,
            updates,
            _stop: stop,
            ctx,
        }
    }

    fn poll(&mut self, editing: bool) -> Option<LensEngine> {
        let latest = self.updates.try_iter().last();
        self.observe(latest, editing)
    }

    fn observe(&mut self, latest: Option<Result<Revision>>, editing: bool) -> Option<LensEngine> {
        if let Some(update) = latest {
            self.pending = match update {
                Ok(rev) if self.base.as_ref() == Some(&rev.bytes) => None,
                other => Some(other),
            };
        }
        if editing {
            return None;
        }
        self.take_update()
    }

    fn take_update(&mut self) -> Option<LensEngine> {
        if matches!(self.pending, Some(Ok(_))) {
            let rev = self.pending.take()?.ok()?;
            self.base = Some(rev.bytes);
            return Some(rev.engine);
        }
        None
    }

    fn save(&mut self, engine: &LensEngine, overwrite: bool) -> Result<()> {
        let expected = if overwrite {
            &self.conflict()?.bytes
        } else {
            self.base.as_ref().context(tr!(lens_no_base))?
        };
        let bytes = heft_lenses::save_if_unchanged(&self.path, engine.config(), expected)?;
        *self = Self::watch(self.path.clone(), Some(bytes.into()), self.ctx.clone());
        Ok(())
    }

    fn conflict(&self) -> Result<&Revision> {
        self.pending
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .context(tr!(lens_no_base))
    }
}

impl HeftApp {
    pub(super) fn apply_lens_path(&mut self, ctx: &egui::Context) -> Result<()> {
        let mut settings = self.settings.clone();
        settings
            .lenses_config_path
            .clone_from(&self.settings_editor.lens_path_draft);
        let path = settings.resolved_lenses_path();
        if path != self.lens_file.path {
            ensure!(!self.studio.dirty, tr!(lens_path_dirty));
            let (file, engine) = LensFile::open(path, &self.lens_cfg.home, ctx.clone());
            ensure!(file.base.is_some(), tr!(lens_no_base));
            self.lens_file = file;
            self.accept_rules(engine);
        }
        self.settings.lenses_config_path = settings.lenses_config_path;
        Ok(())
    }

    pub(super) fn save_rules(&mut self, overwrite: bool) -> Result<()> {
        let engine = LensEngine::new(self.lens_cfg.clone())?;
        self.install_lenses(engine);
        self.lens_file.save(&self.engine, overwrite)?;
        self.studio.dirty = false;
        Ok(())
    }

    pub(super) fn edit_rules(&mut self) {
        self.studio.dirty = true;
        if !self.settings.auto_save_lens_rules {
            self.recompile_lenses();
        } else if let Err(err) = self.save_rules(false) {
            self.push_toast(format!(tr!(failed_saving_yaml_fmt), err = err), true);
        }
    }

    fn accept_rules(&mut self, engine: LensEngine) {
        let selected = self.lens_cfg.dimensions.get(self.studio.selected_dim_idx);
        let cfg = engine.config();
        self.studio.selected_dim_idx = cfg
            .dimensions
            .iter()
            .position(|d| selected.is_some_and(|old| old.dimension == d.dimension))
            .unwrap_or_default();
        self.pane.refresh_saved_view(&self.lens_cfg, cfg);
        self.lens_cfg = cfg.clone();
        self.studio.dirty = false;
        self.install_lenses(engine);
    }

    pub(super) fn refresh_rules(&mut self, root: &mut egui::Ui) {
        let draft =
            self.mark_editor.is_some() || self.new_dim_modal.open || self.add_rule_modal.open;
        if let Some(engine) = self.lens_file.poll(self.studio.dirty || draft) {
            self.accept_rules(engine);
        }
        let Some(pending) = &self.lens_file.pending else {
            return;
        };
        if draft {
            return;
        }
        let theme = self.theme();
        let mut discard = false;
        let mut overwrite = false;
        let color = if pending.is_err() {
            theme.danger
        } else {
            theme.warn
        };
        let panel = egui::Panel::top("lens_file_notice").show_separator_line(false);
        panel.show(root, |ui| {
            notice(ui, color, |ui| {
                ui.set_min_width(ui.available_width());
                if let Err(err) = pending {
                    ui.label(format!(
                        tr!(lens_file_error),
                        self.lens_file.path.display(),
                        err
                    ));
                } else {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr!(lens_conflict));
                        discard = ui.button(tr!(lens_discard)).clicked();
                        overwrite = ui.button(tr!(lens_overwrite)).clicked();
                    });
                }
            });
        });
        if discard && let Err(err) = self.discard_rules() {
            self.push_toast(err.to_string(), true);
        }
        if overwrite && let Err(err) = self.save_rules(true) {
            self.push_toast(err.to_string(), true);
        }
    }

    fn discard_rules(&mut self) -> Result<()> {
        let rev = self.lens_file.conflict()?;
        ensure!(
            std::fs::read(&self.lens_file.path)? == *rev.bytes,
            tr!(lens_changed_again)
        );
        if let Some(engine) = self.lens_file.take_update() {
            self.accept_rules(engine);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn next(file: &mut LensFile, editing: bool) -> Option<LensEngine> {
        let update = file.updates.recv_timeout(Duration::from_secs(5)).unwrap();
        file.observe(Some(update), editing)
    }

    #[test]
    fn replaces_marks_and_views_without_reloading_after_a_local_save() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("custom.yaml");
        let (mut file, engine) = LensFile::open(path.clone(), "/", Default::default());
        file.save(&engine, false)?;
        let mut cfg = engine.into_config();
        for name in ["One", "Two"] {
            cfg.views[0].name = name.into();
            cfg.dimensions[1].marks.clear();
            cfg.dimensions[1]
                .marks
                .insert(name.into(), vec!["/fixture".into()]);
            heft_lenses::save_config(&path, &cfg)?;
            let loaded = next(&mut file, false).unwrap();
            assert_eq!(loaded.config().views[0].name, name);
            assert_eq!(
                loaded.classify_path("/fixture")[&cfg.dimensions[1].dimension],
                name
            );
        }
        Ok(())
    }

    #[test]
    fn dirty_draft_blocks_autosave_and_rechecks_the_version_before_overwrite() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("rules.yaml");
        let (mut file, local) = LensFile::open(path.clone(), "/local", Default::default());
        heft_lenses::save_config(&path, &starter_config("/external"))?;
        assert!(file.save(&local, false).is_err());
        assert!(next(&mut file, true).is_none());
        assert_eq!(file.conflict()?.engine.config().home, "/external");
        heft_lenses::save_config(&path, &starter_config("/newer"))?;
        assert!(file.save(&local, true).is_err());
        assert_eq!(
            LensEngine::from_yaml(&fs::read(&path)?)?.config().home,
            "/newer"
        );
        assert!(next(&mut file, true).is_none());
        assert_eq!(file.conflict()?.engine.config().home, "/newer");
        file.save(&local, true)?;
        assert_eq!(
            LensEngine::from_yaml(&fs::read(&path)?)?.config().home,
            "/local"
        );
        Ok(())
    }

    #[test]
    fn missing_or_invalid_file_is_never_replaced_and_repair_can_be_accepted() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("rules.yaml");
        fs::write(&path, "[")?;
        let (mut file, fallback) = LensFile::open(path.clone(), "/", Default::default());
        assert!(next(&mut file, false).is_none());
        assert!(file.save(&fallback, false).is_err());
        assert_eq!(fs::read(&path)?, b"[");
        fs::remove_file(&path)?;
        assert!(next(&mut file, false).is_none());
        assert!(!path.exists());
        heft_lenses::save_config(&path, &starter_config("/fixed"))?;
        assert!(next(&mut file, true).is_none());
        assert_eq!(file.take_update().unwrap().config().home, "/fixed");
        Ok(())
    }
}

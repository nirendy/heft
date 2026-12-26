use crate::state::PaneState;
use egui::{ComboBox, Ui};
use heft_core::{format::format_bytes, tree::DiskTree};
use heft_lenses::{Amount, Design, DiskIndex, LensEngine, Level, Report, Step};
use heft_ui::{Theme, tr};
mod hierarchy;
mod map;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
};

type Library = BTreeMap<String, BTreeMap<String, Design>>;
fn load(path: &Path) -> anyhow::Result<Library> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_yaml_ng::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Library::new()),
        Err(e) => Err(e.into()),
    }
}
fn save(path: &Path, host: &str, name: &str, design: &Design) -> anyhow::Result<Library> {
    let mut library = load(path)?;
    library
        .entry(host.into())
        .or_default()
        .insert(name.into(), design.clone());
    heft_config::save(path, &library)?;
    Ok(library)
}

enum Update {
    Ready(Arc<DiskIndex>),
    Evaluated(Design, Box<anyhow::Result<Report>>),
}

pub struct Designer {
    tree: std::sync::Weak<DiskTree>,
    engine: std::sync::Weak<LensEngine>,
    selection: map::Selection,
    host: String,
    root: String,
    scope_input: String,
    design: Design,
    path: PathBuf,
    library: Library,
    name: String,
    status: String,
    expression: Option<String>,
    requests: Sender<Design>,
    updates: Receiver<Update>,
    index: Option<Arc<DiskIndex>>,
    report: Option<anyhow::Result<Report>>,
    revision: u64,
}

impl Designer {
    pub fn open(
        ctx: &egui::Context,
        tree: Arc<DiskTree>,
        engine: &Arc<LensEngine>,
        pane: &PaneState,
        folder: &str,
        path: PathBuf,
    ) -> Self {
        let root = tree.root_path.clone();
        let mut route = pane.route.clone();
        for dim in crate::state::incompatible_route_dimensions(
            &route,
            engine.config(),
            heft_core::Resource::Disk,
        ) {
            route.filters.remove(&dim);
            route.arrange.retain(|name| name != &dim);
        }
        let mut design = Design::from_route(folder.to_owned(), route);
        if pane.route.arrange.is_empty() && design.filters.is_empty() {
            design.levels.push(Level::Location);
        }
        let (requests, rx) = mpsc::channel::<Design>();
        let (tx, updates) = mpsc::channel();
        let revision = ctx.cumulative_frame_nr();
        let ctx = ctx.clone();
        let source = Arc::downgrade(&tree);
        let rules = Arc::downgrade(engine);
        let engine = engine.clone();

        std::thread::spawn(move || {
            let index = Arc::new(DiskIndex::new(tree, &engine));
            if tx.send(Update::Ready(index.clone())).is_err() {
                return;
            }
            ctx.request_repaint();
            while let Ok(first) = rx.recv() {
                let design = rx.try_iter().last().unwrap_or(first);
                let report = index.evaluate(&design);
                if tx
                    .send(Update::Evaluated(design, Box::new(report)))
                    .is_err()
                {
                    break;
                }
                ctx.request_repaint();
            }
        });
        let _ = requests.send(design.clone());
        let (library, status) = match load(&path) {
            Ok(l) => (l, String::new()),
            Err(e) => (Library::new(), format!(tr!(design_read_error), e)),
        };
        Self {
            tree: source,
            engine: rules,
            selection: map::Selection::default(),
            host: pane.host_id.to_string(),
            root,
            scope_input: design.scope.clone(),
            design,
            path,
            library,
            name: String::new(),
            status,
            expression: None,
            requests,
            updates,
            index: None,
            report: None,
            revision,
        }
    }

    pub fn current(
        &self,
        pane: &PaneState,
        tree: &Arc<DiskTree>,
        engine: &Arc<LensEngine>,
    ) -> bool {
        self.host == pane.host_id.as_str()
            && self.tree.ptr_eq(&Arc::downgrade(tree))
            && self.engine.ptr_eq(&Arc::downgrade(engine))
    }

    pub fn into_draft(self) -> (String, (String, Design)) {
        (self.host, (self.name, self.design))
    }
    pub fn restore(&mut self, (name, design): (String, Design)) {
        self.design = design;
        self.name = name;
        let status = std::mem::take(&mut self.status);
        self.evaluate();
        self.status = status;
    }

    fn evaluate(&mut self) {
        self.scope_input.clone_from(&self.design.scope);
        self.revision += 1;
        self.selection = map::Selection::default();
        self.report = None;
        self.status.clear();
        let _ = self.requests.send(self.design.clone());
    }

    pub(super) fn lens_controls(&mut self, ui: &mut Ui, name: &str) -> bool {
        if self.expression.is_some() {
            return false;
        }
        let level = Level::Lens(name.to_owned());
        let position = self.design.levels.iter().position(|l| *l == level);
        let group = position.map_or_else(
            || tr!(design_group_lens).to_owned(),
            |i| format!(tr!(design_group_position), i + 1),
        );
        if ui.selectable_label(position.is_some(), group).clicked() {
            if let Some(i) = position {
                self.design.levels.remove(i);
            } else {
                self.design.levels.push(level);
            }
        } else if ui
            .selectable_label(
                self.design.filters.contains_key(name),
                tr!(design_filter_lens),
            )
            .on_hover_text(tr!(design_filter_hint))
            .clicked()
        {
            if self.design.filters.remove(name).is_none() {
                self.design.filters.insert(name.to_owned(), None);
            }
        } else {
            return false;
        }
        self.evaluate();
        true
    }

    pub fn show(&mut self, ui: &mut Ui, theme: &Theme) -> Option<String> {
        let mut edit = None;
        egui::ScrollArea::vertical()
            .id_salt("view_design")
            .show(ui, |ui| {
                while let Ok(update) = self.updates.try_recv() {
                    match update {
                        Update::Ready(index) => self.index = Some(index),
                        Update::Evaluated(d, r) if d == self.design => self.report = Some(*r),
                        _ => {}
                    }
                }
                let Some(index) = &self.index else {
                    ui.spinner();
                    ui.label(tr!(design_loading));
                    return;
                };
                ui.set_width((ui.available_width() - 12.).max(1.));
                let before = self.design.clone();
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(self.expression.is_none(), |ui| {
                        ComboBox::from_id_salt("designs")
                            .selected_text(tr!(design_open))
                            .show_ui(ui, |ui| {
                                if let Some(views) = self.library.get(&self.host) {
                                    for (name, design) in views {
                                        if ui.selectable_label(false, name).clicked() {
                                            self.design = design.clone();
                                            self.scope_input.clone_from(&design.scope);
                                            self.name = name.clone();
                                            self.status.clear();
                                        }
                                    }
                                } else {
                                    ui.weak(tr!(design_empty));
                                }
                                if let Some(engine) = self.engine.upgrade() {
                                    ui.separator();
                                    ui.weak(tr!(design_presets));
                                    for view in engine
                                        .config()
                                        .views
                                        .iter()
                                        .filter(|v| v.resource == heft_core::Resource::Disk)
                                    {
                                        if ui.selectable_label(false, &view.name).clicked() {
                                            self.design = Design::from_route(
                                                self.design.scope.clone(),
                                                view.route.clone(),
                                            );
                                            self.name.clear();
                                        }
                                    }
                                }
                            });
                    });
                    ui.add(
                        egui::TextEdit::singleline(&mut self.name)
                            .hint_text(tr!(design_name))
                            .desired_width(165.),
                    );
                    let name = self.name.trim();
                    let exists = self
                        .library
                        .get(&self.host)
                        .is_some_and(|l| l.contains_key(name));
                    let can_save = self.expression.is_none()
                        && !name.is_empty()
                        && before == self.design
                        && self.scope_input == self.design.scope
                        && matches!(self.report, Some(Ok(_)));
                    if ui
                        .add_enabled(
                            can_save,
                            egui::Button::new(if exists {
                                tr!(design_replace)
                            } else {
                                tr!(design_save)
                            }),
                        )
                        .clicked()
                        || (can_save
                            && ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)
                            }))
                    {
                        match save(&self.path, &self.host, name, &self.design) {
                            Ok(library) => {
                                self.library = library;
                                self.status = format!(tr!(design_saved), name);
                            }
                            Err(e) => self.status = format!(tr!(design_save_error), e),
                        }
                    }
                    if ui
                        .selectable_label(
                            self.expression.is_some(),
                            if self.expression.is_some() {
                                tr!(design_cancel)
                            } else {
                                tr!(design_definition)
                            },
                        )
                        .clicked()
                    {
                        self.status.clear();
                        self.expression = if self.expression.is_some() {
                            None
                        } else {
                            serde_yaml_ng::to_string(&self.design).ok()
                        };
                    }
                    ui.weak(format!(tr!(design_scan), self.host));
                    if !self.status.is_empty() {
                        ui.label(&self.status);
                    }
                });
                if let Some(text) = &mut self.expression {
                    ui.weak(tr!(design_definition_tip));
                    ui.add(
                        egui::TextEdit::multiline(text)
                            .code_editor()
                            .desired_width(f32::INFINITY)
                            .desired_rows(9),
                    );
                    let mut applied = false;
                    ui.horizontal(|ui| {
                        if ui.button(tr!(design_copy)).clicked() {
                            ui.ctx().copy_text(text.clone());
                        }
                        if ui.button(tr!(design_apply)).clicked() {
                            match serde_yaml_ng::from_str::<Design>(text)
                                .map_err(anyhow::Error::from)
                                .and_then(|draft| {
                                    index.validate(&draft)?;
                                    Ok(draft)
                                }) {
                                Ok(design) => {
                                    self.design = design;
                                    applied = true;
                                    self.status.clear();
                                }
                                Err(e) => self.status = e.to_string(),
                            }
                        }
                    });
                    if applied {
                        self.expression = None;
                        self.evaluate();
                    }
                    return;
                }
                ui.separator();
                editor(
                    ui,
                    &mut self.design,
                    index,
                    &self.root,
                    &mut self.scope_input,
                );
                if before != self.design {
                    self.evaluate();
                    return;
                }
                ui.separator();
                match &self.report {
                    None => {
                        ui.spinner();
                        ui.label(tr!(design_busy));
                    }
                    Some(Err(e)) => {
                        ui.colored_label(ui.visuals().error_fg_color, e.to_string());
                    }
                    Some(Ok(report)) => {
                        map::coverage(ui, theme, report, &mut self.selection);
                        ui.push_id(self.revision, |ui| {
                            if !matches!(self.selection, map::Selection::Block(..)) {
                                map::inspect(ui, index, report, &mut self.selection);
                            }
                        });
                        edit = hierarchy::show(ui, &mut self.design, index, report, self.revision);
                        if before != self.design {
                            self.evaluate();
                            return;
                        }
                        ui.push_id(self.revision, |ui| {
                            edit = map::show(ui, theme, &self.design, report, &mut self.selection);
                            if matches!(self.selection, map::Selection::Block(..)) {
                                map::inspect(ui, index, report, &mut self.selection);
                            }
                            details(ui, index, report);
                        });
                    }
                }
            });
        edit
    }
}

fn label(level: &Level) -> &str {
    match level {
        Level::Location => tr!(design_component),
        Level::Lens(dim) => dim,
    }
}

fn editor(ui: &mut Ui, d: &mut Design, index: &DiskIndex, root: &str, scope_input: &mut String) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(tr!(design_scope));
        let field = ui.add(egui::TextEdit::singleline(scope_input).desired_width(330.));
        if field.lost_focus() {
            d.scope.clone_from(scope_input);
        }
        ComboBox::from_id_salt("folder")
            .selected_text(tr!(design_folder))
            .show_ui(ui, |ui| {
                let tree = index.tree();
                let Some(id) = tree.find_by_path(&d.scope) else {
                    ui.weak(tr!(design_missing_scope));
                    return;
                };
                if id != tree.root && ui.selectable_label(false, tr!(design_up)).clicked() {
                    d.scope = tree.full_path(tree.get(id).parent);
                }
                for child in tree.children(id) {
                    let node = tree.get(child);
                    if matches!(
                        node.kind,
                        heft_core::tree::NodeKind::Dir | heft_core::tree::NodeKind::Mount
                    ) && ui
                        .selectable_label(
                            false,
                            format!("{} · {}", node.name, format_bytes(node.allocated_size)),
                        )
                        .clicked()
                    {
                        d.scope = tree.full_path(child);
                    }
                }
            });
        if ui.button(tr!(design_root)).on_hover_text(root).clicked() {
            *scope_input = root.to_owned();
            d.scope = root.into();
        }
    });
    let mut remove = None;
    for (dim, mark) in &mut d.filters {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!(tr!(design_condition), dim));
            ComboBox::from_id_salt(("mark", dim))
                .selected_text(
                    mark.as_ref()
                        .map_or_else(|| tr!(unmarked).to_owned(), |value| format!("“{value}”")),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(mark, None, tr!(unmarked));
                    if let Some(values) = index.choices.get(dim) {
                        for value in values {
                            ui.selectable_value(mark, Some(value.clone()), format!("“{value}”"));
                        }
                    }
                });
            if ui.small_button(tr!(design_remove_filter)).clicked() {
                remove = Some(dim.clone());
            }
        });
    }
    if let Some(dim) = remove {
        d.filters.remove(&dim);
    }
    ui.horizontal_wrapped(|ui| {
        ComboBox::from_id_salt("condition")
            .selected_text(tr!(design_add_filter))
            .show_ui(ui, |ui| {
                for dim in index.choices.keys() {
                    if !d.filters.contains_key(dim) && ui.selectable_label(false, dim).clicked() {
                        d.filters.insert(dim.clone(), None);
                    }
                }
            });
        ui.weak(tr!(design_all_conditions));
    });
    levels_editor(ui, &mut d.levels, index, &[], tr!(design_group_by));
}

fn levels_editor(
    ui: &mut Ui,
    levels: &mut Vec<Level>,
    index: &DiskIndex,
    path: &[Step],
    title: &str,
) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(title);
        let mut change = None;
        for (i, level) in levels.iter().enumerate() {
            ui.push_id(i, |ui| {
                ui.label(format!("{}. {}", i + 1, label(level)));
                if i > 0
                    && ui
                        .small_button("<")
                        .on_hover_text(tr!(design_earlier))
                        .clicked()
                {
                    change = Some((i, i - 1));
                }
                if i + 1 < levels.len()
                    && ui
                        .small_button(">")
                        .on_hover_text(tr!(design_later))
                        .clicked()
                {
                    change = Some((i, i + 1));
                }
                if ui
                    .small_button("×")
                    .on_hover_text(tr!(design_remove_level))
                    .clicked()
                {
                    change = Some((i, i));
                }
            });
        }
        if let Some((a, b)) = change {
            if a == b {
                levels.remove(a);
            } else {
                levels.swap(a, b);
            }
        }
        ComboBox::from_id_salt("level")
            .selected_text(tr!(design_add_level))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(false, tr!(design_next_component))
                    .clicked()
                {
                    levels.push(Level::Location);
                }
                for dim in index.choices.keys() {
                    let level = Level::Lens(dim.clone());
                    if !levels.contains(&level)
                        && !path.iter().any(|step| step.by == level)
                        && ui.selectable_label(false, dim).clicked()
                    {
                        levels.push(level);
                    }
                }
            });
    });
}

fn amount(a: Amount) -> String {
    if a.items == 1 {
        format!(tr!(design_one_item), format_bytes(a.bytes))
    } else {
        format!(tr!(design_amount), format_bytes(a.bytes), a.items)
    }
}
fn share(a: Amount, total: Amount, basis: &str) -> String {
    if total.bytes == 0 {
        return format!(tr!(design_no_bytes), amount(a), basis);
    }
    format!(
        tr!(design_share),
        amount(a),
        100. * a.bytes as f64 / total.bytes as f64,
        basis
    )
}

fn details(ui: &mut Ui, index: &DiskIndex, r: &Report) {
    ui.collapsing(tr!(design_help), |ui| {
        ui.label(tr!(design_counting));
        ui.label(tr!(design_storage));
    });
    ui.separator();
    items(
        ui,
        index,
        &r.members,
        format!(tr!(design_all_paths), r.members.len()),
    );
}

fn items(ui: &mut Ui, index: &DiskIndex, ids: &[usize], title: String) {
    if ids.is_empty() {
        ui.label(title);
        return;
    }
    egui::CollapsingHeader::new(title).show(ui, |ui| paths(ui, index, ids, None));
}

fn paths(ui: &mut Ui, index: &DiskIndex, ids: &[usize], report: Option<&Report>) {
    let height = ui.text_style_height(&egui::TextStyle::Body);
    egui::ScrollArea::vertical()
        .max_height(230.)
        .show_rows(ui, height, ids.len(), |ui, rows| {
            for &id in &ids[rows] {
                let a = index.item(id);
                let mut row = a.path.clone();
                for step in report.into_iter().flat_map(|r| r.item_path(id)) {
                    if let Level::Lens(dim) = step.by
                        && let Some(mark) = step.value
                    {
                        row.push_str(&format!("    ·    {dim} = {mark}"));
                    }
                }
                ui.add(
                    egui::Label::new(format!(
                        tr!(design_item),
                        amount(Amount {
                            bytes: a.bytes,
                            items: a.count
                        }),
                        row
                    ))
                    .truncate()
                    .selectable(true),
                )
                .on_hover_ui(|ui| {
                    ui.label(&a.path);
                    for (dim, mark) in a.marks.iter() {
                        ui.label(format!("{dim} = {mark}"));
                    }
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Event, Pos2, RawInput, Shape};
    use heft_core::tree::{EntryStats, NodeKind};
    use heft_lenses::{LensRoute, starter_config};

    #[test]
    fn save_round_trip_preserves_host_scope_conditions_and_order() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("views.yaml");
        let mut design = Design::from_route("/demo".into(), LensRoute::default());
        design.levels = vec![
            Level::Location,
            Level::Lens("Location".into()),
            Level::Location,
        ];
        design.filters.insert("Material".into(), None);
        save(&file, "a", "demo", &design).unwrap();
        save(
            &file,
            "b",
            "demo",
            &Design::from_route("/".into(), LensRoute::default()),
        )
        .unwrap();
        assert_eq!(load(&file).unwrap()["a"]["demo"], design);
        std::fs::write(&file, "[").unwrap();
        assert!(save(&file, "a", "demo", &design).is_err());
        assert_eq!(std::fs::read_to_string(file).unwrap(), "[");
    }

    fn frame(ctx: &Context, designer: &mut Designer, events: Vec<Event>) -> Vec<(String, Pos2)> {
        let input = RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(1280., 900.),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            ui.horizontal(|ui| {
                designer.lens_controls(ui, "Project");
            });
            designer.show(ui, &heft_ui::theme_for(Default::default()));
        });
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .filter_map(|shape| match shape.shape {
                Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    t.visual_bounding_rect().center(),
                )),
                _ => None,
            })
            .collect()
    }

    fn click(ctx: &Context, designer: &mut Designer, text: &str) {
        let labels = frame(ctx, designer, vec![]);
        let pos = labels
            .iter()
            .find(|(s, _)| s.starts_with(text))
            .unwrap_or_else(|| panic!("{text:?} {labels:?}"))
            .1;
        for pressed in [true, false] {
            frame(
                ctx,
                designer,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
    }

    #[test]
    fn inspector_toggles_group_and_filter_independently_on_the_same_view() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let engine = Arc::new(LensEngine::new(starter_config("/demo")).unwrap());
        let mut designer = Designer::open(
            &ctx,
            Arc::new(DiskTree::new("/demo")),
            &engine,
            &PaneState::placeholder(),
            "/demo",
            dir.path().join("views.yaml"),
        );
        assert_eq!(designer.design.levels, [Level::Location]);
        click(&ctx, &mut designer, tr!(design_group_lens));
        click(&ctx, &mut designer, tr!(design_filter_lens));
        assert_eq!(designer.design.filters["Project"], None);
        assert_eq!(
            designer.design.levels,
            [Level::Location, Level::Lens("Project".into())]
        );
        click(&ctx, &mut designer, &format!(tr!(design_group_position), 2));
        assert_eq!(designer.design.levels, [Level::Location]);
        assert!(designer.design.filters.contains_key("Project"));
        click(&ctx, &mut designer, tr!(design_filter_lens));
        assert!(designer.design.filters.is_empty());
    }

    #[test]
    fn designer_expands_paths_and_reopens_a_saved_route() {
        let ctx = Context::default();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("views.yaml");
        let mut tree = DiskTree::new("/demo");
        tree.add_child(
            0,
            "sample".into(),
            NodeKind::File,
            EntryStats {
                logical_size: 21,
                allocated_size: 42,
                file_count: 1,
                mtime: 0,
            },
        );
        tree.finalize_sizes();
        let engine = Arc::new(LensEngine::new(starter_config("/demo")).unwrap());
        let mut pane = PaneState::placeholder();
        pane.route = LensRoute {
            filters: [("Material".into(), None)].into(),
            arrange: vec!["Project".into()],
        };
        let tree = Arc::new(tree);
        let mut designer =
            Designer::open(&ctx, tree.clone(), &engine, &pane, "/demo", file.clone());
        designer.name = "demo".into();
        let start = std::time::Instant::now();
        while designer.report.is_none() {
            frame(&ctx, &mut designer, vec![]);
            assert!(start.elapsed().as_secs() < 5);
        }
        click(&ctx, &mut designer, tr!(design_definition));
        designer.expression = Some("levels: [".into());
        click(&ctx, &mut designer, tr!(design_save));
        assert!(!file.exists());
        click(&ctx, &mut designer, tr!(design_apply));
        assert!(designer.expression.is_some() && !designer.status.is_empty());
        designer.expression = Some(serde_yaml_ng::to_string(&designer.design).unwrap());
        click(&ctx, &mut designer, tr!(design_apply));
        assert!(designer.expression.is_none());
        while designer.report.is_none() {
            frame(&ctx, &mut designer, vec![]);
            assert!(start.elapsed().as_secs() < 5);
        }
        click(&ctx, &mut designer, tr!(design_save));
        assert_eq!(load(&file).unwrap()["local"]["demo"], designer.design);
        click(&ctx, &mut designer, tr!(design_none));
        assert!(
            frame(&ctx, &mut designer, vec![])
                .iter()
                .any(|(s, _)| s.contains("/demo/sample"))
        );
        click(&ctx, &mut designer, tr!(design_close));
        click(&ctx, &mut designer, "Project ·");
        for _ in 0..15 {
            frame(&ctx, &mut designer, vec![]);
        }
        click(&ctx, &mut designer, &format!(tr!(design_paths), 1));
        for _ in 0..15 {
            frame(&ctx, &mut designer, vec![]);
        }
        assert!(
            frame(&ctx, &mut designer, vec![])
                .iter()
                .any(|(s, _)| s.contains("/demo/sample"))
        );
        click(&ctx, &mut designer, tr!(design_split));
        frame(&ctx, &mut designer, vec![]);
        click(&ctx, &mut designer, tr!(design_next_component));
        assert_eq!(designer.design.branches[0].levels, vec![Level::Location]);
        assert!(designer.design.branches[0].under[0].value.is_none());
        while designer.report.is_none() {
            frame(&ctx, &mut designer, vec![]);
            assert!(start.elapsed().as_secs() < 5);
        }
        click(&ctx, &mut designer, tr!(design_replace));
        assert_eq!(load(&file).unwrap()["local"]["demo"], designer.design);
        pane.route = LensRoute {
            arrange: vec!["absent".into()],
            filters: [("absent".into(), None)].into(),
        };
        let mut reopened = Designer::open(&ctx, tree, &engine, &pane, "/demo", file);
        while reopened.report.is_none() {
            frame(&ctx, &mut reopened, vec![]);
            assert!(start.elapsed().as_secs() < 5);
        }
        assert!(reopened.design.levels.is_empty() && reopened.design.filters.is_empty());
        click(&ctx, &mut reopened, tr!(design_open));
        frame(&ctx, &mut reopened, vec![]);
        click(&ctx, &mut reopened, "demo");
        assert_eq!(reopened.design, designer.design);
        click(&ctx, &mut reopened, tr!(design_add_level));
        frame(&ctx, &mut reopened, vec![]);
        click(&ctx, &mut reopened, tr!(design_next_component));
        assert_eq!(reopened.design.levels[1], Level::Location);
        click(&ctx, &mut reopened, "<");
        assert_eq!(reopened.design.levels[0], Level::Location);
        click(&ctx, &mut reopened, "×");
        assert_eq!(reopened.design.levels, designer.design.levels);
        click(&ctx, &mut reopened, tr!(design_remove_filter));
        assert!(reopened.design.filters.is_empty());
        click(&ctx, &mut reopened, tr!(design_add_filter));
        frame(&ctx, &mut reopened, vec![]);
        click(&ctx, &mut reopened, "Material");
        assert_eq!(reopened.design, designer.design);
    }
}

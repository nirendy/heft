use crate::state::PaneState;
use egui::{ComboBox, Ui};
use heft_core::{format::format_bytes, tree::DiskTree};
use heft_lenses::{Amount, Design, DiskIndex, LensEngine, Level, Report};
use heft_ui::tr;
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
    host: String,
    root: String,
    design: Design,
    path: PathBuf,
    library: Library,
    name: String,
    status: String,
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
        engine: &LensEngine,
        pane: &PaneState,
        folder: &str,
        path: PathBuf,
    ) -> Self {
        let root = tree.root_path.clone();
        let design = Design::from_route(folder.to_owned(), pane.route.clone());
        let (requests, rx) = mpsc::channel::<Design>();
        let (tx, updates) = mpsc::channel();
        let revision = ctx.cumulative_frame_nr();
        let ctx = ctx.clone();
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
            host: pane.host_id.to_string(),
            root,
            design,
            path,
            library,
            name: String::new(),
            status,
            requests,
            updates,
            index: None,
            report: None,
            revision,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        let mut open = true;
        egui::Window::new(tr!(design_title))
            .open(&mut open)
            .default_size([850., 630.])
            .vscroll(true)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&self.host);
                    ui.label(format!(tr!(design_scan), self.root));
                });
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
                let before = self.design.clone();
                ui.horizontal_wrapped(|ui| {
                    ComboBox::from_id_salt("designs")
                        .selected_text(tr!(design_open))
                        .show_ui(ui, |ui| {
                            if let Some(views) = self.library.get(&self.host) {
                                for (name, design) in views {
                                    if ui.selectable_label(false, name).clicked() {
                                        self.design = design.clone();
                                        self.name = name.clone();
                                        self.status.clear();
                                    }
                                }
                            } else {
                                ui.weak(tr!(design_empty));
                            }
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
                    if ui
                        .add_enabled(
                            !name.is_empty()
                                && before == self.design
                                && matches!(self.report, Some(Ok(_))),
                            egui::Button::new(if exists {
                                tr!(design_replace)
                            } else {
                                tr!(design_save)
                            }),
                        )
                        .clicked()
                    {
                        match save(&self.path, &self.host, name, &self.design) {
                            Ok(library) => {
                                self.library = library;
                                self.status = format!(tr!(design_saved), name);
                            }
                            Err(e) => self.status = format!(tr!(design_save_error), e),
                        }
                    }
                    ui.label(&self.status);
                });
                ui.separator();
                editor(ui, &mut self.design, index, &self.root);
                if before != self.design {
                    self.revision += 1;
                    self.report = None;
                    self.status.clear();
                    let _ = self.requests.send(self.design.clone());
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
                        ui.push_id(self.revision, |ui| results(ui, &self.design, index, report));
                    }
                }
            });
        open
    }
}

fn label(level: &Level) -> &str {
    match level {
        Level::Location => tr!(design_component),
        Level::Lens(dim) => dim,
    }
}

fn editor(ui: &mut Ui, d: &mut Design, index: &DiskIndex, root: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(tr!(design_scope));
        ui.add(egui::TextEdit::singleline(&mut d.scope).desired_width(380.));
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
        if ui.button(tr!(design_root)).clicked() {
            d.scope = root.into();
        }
    });
    let mut remove = None;
    for (dim, mark) in &mut d.filters {
        ui.horizontal(|ui| {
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
    ui.horizontal_wrapped(|ui| {
        ui.strong(tr!(design_group_by));
        let mut change = None;
        for (i, level) in d.levels.iter().enumerate() {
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
                if i + 1 < d.levels.len()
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
                d.levels.remove(a);
            } else {
                d.levels.swap(a, b);
            }
        }
        ComboBox::from_id_salt("level")
            .selected_text(tr!(design_add_level))
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(false, tr!(design_next_component))
                    .clicked()
                {
                    d.levels.push(Level::Location);
                }
                for dim in index.choices.keys() {
                    let level = Level::Lens(dim.clone());
                    if !d.levels.contains(&level) && ui.selectable_label(false, dim).clicked() {
                        d.levels.push(level);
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

fn results(ui: &mut Ui, d: &Design, index: &DiskIndex, r: &Report) {
    let selected = r.groups[0].amount;
    ui.strong(format!(
        tr!(design_totals),
        amount(r.scope),
        share(selected, r.scope, tr!(design_scope_basis))
    ));
    if selected.bytes == 0 {
        ui.label(tr!(design_no_items));
    }
    if let Some(c) = &r.coverage {
        ui.label(format!(
            tr!(design_marked),
            share(c.matched, selected, tr!(design_selected_basis))
        ));
        items(
            ui,
            index,
            &c.unmatched_ids,
            format!(
                tr!(design_unmatched),
                share(c.unmatched, selected, tr!(design_selected_basis))
            ),
        );
        items(
            ui,
            index,
            &c.overlap_ids,
            format!(
                tr!(design_overlap),
                share(c.overlap, selected, tr!(design_selected_basis))
            ),
        );
        ui.weak(tr!(design_union));
    } else {
        ui.weak(tr!(design_path_only));
    }
    for (i, (level, s)) in d.levels.iter().zip(&r.levels).enumerate() {
        let marked = s
            .marked
            .map(|a| {
                format!(
                    tr!(design_lens_total),
                    share(a, selected, tr!(design_selected_basis))
                )
            })
            .unwrap_or_default();
        ui.label(format!(
            tr!(design_split),
            i + 1,
            label(level),
            s.groups,
            s.split,
            s.parents,
            marked
        ));
    }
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
    branches(ui, d, index, r, 0, 0);
}

fn items(ui: &mut Ui, index: &DiskIndex, ids: &[usize], title: String) {
    if ids.is_empty() {
        ui.label(title);
        return;
    }
    egui::CollapsingHeader::new(title).show(ui, |ui| {
        let height = ui.text_style_height(&egui::TextStyle::Body);
        egui::ScrollArea::vertical().max_height(230.).show_rows(
            ui,
            height,
            ids.len(),
            |ui, rows| {
                for &id in &ids[rows] {
                    let a = index.item(id);
                    ui.add(
                        egui::Label::new(format!(
                            tr!(design_item),
                            amount(Amount {
                                bytes: a.bytes,
                                items: a.count
                            }),
                            a.path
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
            },
        );
    });
}

fn branches(ui: &mut Ui, d: &Design, index: &DiskIndex, r: &Report, parent: usize, depth: usize) {
    let p = &r.groups[parent];
    if p.children.is_empty() {
        return;
    }
    let level = &d.levels[depth];
    let page_id = ui.scope_id().with(("page", parent));
    let mut page = ui.data(|data| data.get_temp::<usize>(page_id).unwrap_or(0));
    const PAGE: usize = 50;
    page = page.min((p.children.len() - 1) / PAGE);
    if p.children.len() > PAGE {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(page > 0, egui::Button::new(tr!(design_previous)))
                .clicked()
            {
                page -= 1;
            }
            ui.label(format!(
                tr!(design_page),
                page + 1,
                p.children.len().div_ceil(PAGE)
            ));
            if ui
                .add_enabled(
                    (page + 1) * PAGE < p.children.len(),
                    egui::Button::new(tr!(design_next)),
                )
                .clicked()
            {
                page += 1;
            }
        });
        ui.data_mut(|data| data.insert_temp(page_id, page));
    }
    for id in p.children.clone().skip(page * PAGE).take(PAGE) {
        let group = &r.groups[id];
        let key = match (&group.key, level) {
            (Some(key), _) => format!("“{key}”"),
            (None, Level::Location) => tr!(design_end).into(),
            (None, _) => tr!(unmarked).into(),
        };
        let title = format!(
            "{} · {key}    {}",
            label(level),
            share(group.amount, p.amount, tr!(design_parent_basis))
        );
        egui::CollapsingHeader::new(title)
            .id_salt(id)
            .show(ui, |ui| {
                items(
                    ui,
                    index,
                    &r.members[group.members.clone()],
                    format!(tr!(design_paths), group.members.len()),
                );
                branches(ui, d, index, r, id, depth + 1);
            });
    }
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
            assert!(designer.show(ui.ctx()));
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
        let engine = LensEngine::new(starter_config("/demo")).unwrap();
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
        click(&ctx, &mut designer, tr!(design_save));
        assert_eq!(load(&file).unwrap()["local"]["demo"], designer.design);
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
        pane.route = LensRoute::default();
        let mut reopened = Designer::open(&ctx, tree, &engine, &pane, "/demo", file);
        while reopened.report.is_none() {
            frame(&ctx, &mut reopened, vec![]);
            assert!(start.elapsed().as_secs() < 5);
        }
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

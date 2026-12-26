use super::{items, label, levels_editor, share};
use egui::{ComboBox, Ui};
use heft_lenses::{Design, DiskIndex, Level, Report, Step};
use heft_ui::tr;

pub(super) fn show(
    ui: &mut Ui,
    d: &mut Design,
    index: &DiskIndex,
    r: &Report,
    revision: u64,
) -> Option<String> {
    let mut edit = None;
    ui.separator();
    ui.strong(tr!(design_branch_title));
    ui.weak(tr!(design_branch_tip));
    let mut remove = None;
    for (i, branch) in d.branches.iter().enumerate() {
        if !r.active_branches.contains(&i) {
            ui.horizontal_wrapped(|ui| {
                ui.weak(format!(tr!(design_inactive), title(&branch.under)));
                if ui.small_button(tr!(design_forget)).clicked() {
                    remove = Some(i);
                }
            });
        }
    }
    if let Some(i) = remove {
        d.branches.remove(i);
    }
    branches(ui, d, index, r, 0, revision, &mut edit);
    ui.separator();
    edit
}

pub(super) fn title(path: &[Step]) -> String {
    path.iter()
        .map(|step| {
            format!(
                "{} · {}",
                label(&step.by),
                super::map::group_name(&step.by, step.value.as_deref())
            )
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

fn branches(
    ui: &mut Ui,
    d: &mut Design,
    index: &DiskIndex,
    r: &Report,
    parent: usize,
    revision: u64,
    edit: &mut Option<String>,
) {
    let p = &r.groups[parent];
    if p.children.is_empty() {
        return;
    }
    let page_id = ui.scope_id().with(("page", r.path(parent)));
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
        let path = r.path(id);
        let custom = d.branches.iter().any(|b| b.under == path);
        let header = format!(
            "{}    {}",
            title(&path[path.len() - 1..]),
            share(group.amount, p.amount, tr!(design_parent_basis))
        );
        let state_id = ui.make_persistent_id(("branch", &path));
        let mut expanded = ui
            .data(|data| data.get_temp::<bool>(state_id))
            .unwrap_or(false);
        ui.push_id(&path, |ui| {
            ui.horizontal_wrapped(|ui| {
                let arrow = ui.small_button(if expanded { "−" } else { "+" });
                let name = ui.selectable_label(expanded, header);
                if arrow.clicked() || name.clicked() {
                    expanded = !expanded;
                }
                let mut next = None;
                let selected = match &group.next {
                    Some(level) => format!(tr!(design_then), label(level)),
                    None if custom => tr!(design_stop).to_owned(),
                    None => tr!(design_split).to_owned(),
                };
                ComboBox::from_id_salt("split")
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(!custom, tr!(design_inherit)).clicked() {
                            next = Some(None);
                        }
                        if ui
                            .selectable_label(custom && group.next.is_none(), tr!(design_stop))
                            .clicked()
                        {
                            next = Some(Some(vec![]));
                        }
                        ui.separator();
                        if ui
                            .selectable_label(false, tr!(design_next_component))
                            .clicked()
                        {
                            next = Some(Some(vec![Level::Location]));
                        }
                        ui.weak(tr!(design_preview));
                        let previews = preview_options(ui, index, r, id, revision);
                        for (name, preview) in index.choices.keys().zip(previews.iter()) {
                            let candidate = Level::Lens(name.clone());
                            if !path.iter().any(|s| s.by == candidate)
                                && ui
                                    .selectable_label(
                                        group.next.as_ref() == Some(&candidate),
                                        preview,
                                    )
                                    .clicked()
                            {
                                *edit = Some(name.clone());
                                next = Some(Some(vec![candidate]));
                            }
                        }
                    });
                if let Some(next) = next {
                    expanded = next.as_ref().is_some_and(|v| !v.is_empty());
                    if !expanded || next.as_ref().and_then(|v| v.first()) != group.next.as_ref() {
                        d.set_branch(path.clone(), next);
                    }
                }
                if custom {
                    ui.colored_label(ui.visuals().hyperlink_color, tr!(design_custom));
                }
            });
            if expanded {
                ui.indent("inside", |ui| {
                    let mut levels = d.continuation(&path).to_vec();
                    let before = levels.clone();
                    levels_editor(ui, &mut levels, index, &path, tr!(design_here));
                    if levels != before {
                        d.set_branch(path.clone(), Some(levels));
                    }
                    if let Some(Level::Lens(name)) = &group.next {
                        let marked = r.groups[group.children.clone()]
                            .iter()
                            .filter(|g| g.key.is_some())
                            .map(|g| g.amount.bytes)
                            .sum::<u64>();
                        ui.weak(format!(
                            tr!(design_local),
                            name,
                            100. * marked as f64 / group.amount.bytes as f64,
                            group_count(group.children.len())
                        ));
                    }
                    branches(ui, d, index, r, id, revision, edit);
                    items(
                        ui,
                        index,
                        &r.members[group.members.clone()],
                        format!(tr!(design_paths), group.members.len()),
                    );
                });
            }
        });
        ui.data_mut(|data| data.insert_temp(state_id, expanded));
    }
}

fn group_count(count: usize) -> String {
    if count == 1 {
        tr!(design_constant).to_owned()
    } else {
        format!(tr!(design_groups), count)
    }
}

fn preview_options(
    ui: &Ui,
    index: &DiskIndex,
    r: &Report,
    id: usize,
    revision: u64,
) -> std::sync::Arc<Vec<String>> {
    let group = &r.groups[id];
    let cache = ui.make_persistent_id(("suggestions", revision, id));
    ui.data(|data| data.get_temp::<std::sync::Arc<Vec<String>>>(cache))
        .unwrap_or_else(|| {
            let rows = index
                .choices
                .keys()
                .map(|name| {
                    let mut bytes = 0;
                    let mut keys = std::collections::BTreeSet::new();
                    for &member in &r.members[group.members.clone()] {
                        let item = index.item(member);
                        let mark = item.marks.get(name);
                        if mark.is_some() {
                            bytes += item.bytes;
                        }
                        keys.insert(mark);
                    }
                    format!(
                        tr!(design_candidate),
                        name,
                        100. * bytes as f64 / group.amount.bytes as f64,
                        group_count(keys.len())
                    )
                })
                .collect::<Vec<_>>();
            let previews = std::sync::Arc::new(rows);
            ui.data_mut(|data| data.insert_temp(cache, previews.clone()));
            previews
        })
}

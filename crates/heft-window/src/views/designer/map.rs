use super::{amount, label, paths, share};
use egui::{Align2, Color32, FontId, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use heft_core::format::format_bytes;
use heft_lenses::{Amount, Breakdown, Design, DiskIndex, Level, Report};
use heft_ui::{Theme, lerp_color, tr};

#[derive(Debug, Default, Copy, Clone, PartialEq, Hash)]
pub(super) enum Selection {
    #[default]
    None,
    Single,
    Overlap,
    Unmatched,
    Untested,
    Block(usize, usize),
}

impl Selection {
    fn toggle(&mut self, target: Self) {
        *self = if *self == target { Self::None } else { target };
    }
}

fn percent(part: u64, total: u64) -> String {
    if total == 0 {
        "—".into()
    } else {
        format!("{:.1}%", 100. * part as f64 / total as f64)
    }
}

pub(super) fn coverage(ui: &mut Ui, t: &Theme, r: &Report, selection: &mut Selection) {
    let selected = r.groups[0].amount;
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!(
                tr!(design_totals),
                amount(r.scope),
                share(selected, r.scope, tr!(design_scope_basis))
            ))
            .strong()
            .size(14.),
        );
    });
    if selected.bytes == 0 {
        ui.label(tr!(design_no_items));
        return;
    }
    let Some(c) = &r.coverage else {
        ui.weak(tr!(design_path_only));
        return;
    };
    let mut segments = vec![
        (Selection::Single, tr!(design_single), c.single, t.accent),
        (
            Selection::Overlap,
            tr!(design_multiple),
            c.overlap,
            t.accent2,
        ),
        (
            Selection::Unmatched,
            tr!(design_none),
            c.unmatched,
            t.neutral,
        ),
    ];
    if c.untested.bytes > 0 {
        segments.push((
            Selection::Untested,
            tr!(design_untested),
            c.untested,
            t.warn,
        ));
    }
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.), Sense::hover());
    let mut start = 0;
    for (i, (key, name, value, color)) in segments.iter().enumerate() {
        if value.bytes == 0 {
            continue;
        }
        let x = |n: u64| bar.left() + bar.width() * (n as f64 / selected.bytes as f64) as f32;
        let rect = Rect::from_min_max(
            pos2(x(start), bar.top()),
            pos2(x(start + value.bytes), bar.bottom()),
        );
        start += value.bytes;
        let response = ui.interact(rect, ui.scope_id().with(("coverage", i)), Sense::click());
        ui.painter().rect_filled(rect, 2., *color);
        if response.hovered() || *selection == *key {
            ui.painter()
                .rect_stroke(rect, 2., Stroke::new(2., t.text), StrokeKind::Inside);
        }
        if response
            .on_hover_text(format!(
                "{name} · {}",
                share(*value, selected, tr!(design_selected_basis))
            ))
            .clicked()
        {
            selection.toggle(*key);
        }
    }
    ui.horizontal_wrapped(|ui| {
        for (key, name, value, color) in segments {
            let text = format!(
                "{name}   {}   {}",
                format_bytes(value.bytes),
                percent(value.bytes, selected.bytes)
            );
            let (dot, _) = ui.allocate_exact_size(vec2(10., 10.), Sense::hover());
            ui.painter().rect_filled(dot, 2., color);
            if ui.selectable_label(*selection == key, text).clicked() {
                selection.toggle(key);
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!(
            tr!(design_coverage),
            amount(c.matched),
            percent(c.matched.bytes, selected.bytes)
        ));
        ui.weak(tr!(design_union));
    });
}

pub(super) fn group_name(level: &Level, key: Option<&str>) -> String {
    match (level, key) {
        (_, Some(value)) => format!("“{value}”"),
        (Level::Location, None) => tr!(design_end).into(),
        (_, None) => tr!(unmarked).into(),
    }
}

fn hatch(ui: &Ui, rect: Rect, color: Color32) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let mut x = rect.left() - rect.height();
    while x < rect.right() {
        painter.line_segment(
            [pos2(x, rect.bottom()), pos2(x + rect.height(), rect.top())],
            Stroke::new(1., color),
        );
        x += 10.;
    }
}

pub(super) fn inspect(ui: &mut Ui, index: &DiskIndex, r: &Report, selection: &mut Selection) {
    let coverage = r.coverage.as_ref();
    let (title, value, ids) = match (*selection, coverage) {
        (Selection::None, _) => return,
        (Selection::Block(id, _), _) => {
            let mut next = id;
            let mut labels = Vec::new();
            while next != 0 {
                let group = &r.groups[next];
                let level = r.groups[group.parent].next.as_ref().unwrap();
                labels.push(format!(
                    "{} · {}",
                    label(level),
                    group_name(level, group.key.as_deref())
                ));
                next = group.parent;
            }
            labels.reverse();
            let g = &r.groups[id];
            (
                labels.join("  /  "),
                g.amount,
                &r.members[g.members.clone()],
            )
        }
        (Selection::Untested, Some(c)) => (
            tr!(design_untested).to_owned(),
            c.untested,
            c.untested_ids.as_slice(),
        ),
        (Selection::Single, Some(c)) => (
            tr!(design_single).to_owned(),
            c.single,
            c.single_ids.as_slice(),
        ),
        (Selection::Overlap, Some(c)) => (
            tr!(design_multiple).to_owned(),
            c.overlap,
            c.overlap_ids.as_slice(),
        ),
        (Selection::Unmatched, Some(c)) => (
            tr!(design_none).to_owned(),
            c.unmatched,
            c.unmatched_ids.as_slice(),
        ),
        _ => return,
    };
    ui.horizontal_wrapped(|ui| {
        ui.strong(title);
        ui.label(share(value, r.groups[0].amount, tr!(design_selected_basis)));
        if ui.small_button(tr!(design_close)).clicked() {
            *selection = Selection::None;
        }
    });
    if !ids.is_empty() {
        ui.push_id(*selection, |ui| paths(ui, index, ids, Some(r)));
    }
}

fn focused_stats(r: &Report, range: std::ops::Range<usize>, lens: bool) -> Breakdown {
    let mut stats = Breakdown {
        groups: range.len(),
        marked: lens.then(Amount::default),
        ..Default::default()
    };
    for id in range {
        let g = &r.groups[id];
        let siblings = &r.groups[g.parent].children;
        if siblings.start == id {
            stats.parents += 1;
            stats.split += usize::from(siblings.len() > 1);
        }
        if g.key.is_some()
            && let Some(marked) = &mut stats.marked
        {
            marked.bytes += g.amount.bytes;
            marked.items += g.amount.items;
        }
    }
    stats
}

pub(super) fn show(
    ui: &mut Ui,
    t: &Theme,
    d: &Design,
    r: &Report,
    selection: &mut Selection,
) -> Option<String> {
    let mut edit = None;
    let total = r.groups[0].amount.bytes;
    if !ui.ctx().egui_wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        *selection = Selection::None;
    }

    if total == 0 {
        return None;
    }
    if d.levels.is_empty() {
        ui.label(tr!(design_empty_levels));
        return None;
    }
    let focus_id = ui.scope_id().with("map_focus");
    let mut focus = ui
        .data(|memory| memory.get_temp::<(usize, usize)>(focus_id))
        .filter(|(id, depth)| *id < r.groups.len() && *depth < r.levels.len());
    if let Some((id, _)) = focus {
        let g = &r.groups[id];
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr!(design_reset_focus)).clicked() {
                focus = None;
                *selection = Selection::None;
            }
            ui.strong(format!(
                tr!(design_focused),
                super::hierarchy::title(&r.path(id)),
                amount(g.amount)
            ));
        });
    }
    let root = focus.map_or(0, |(id, _)| id);
    let skip = focus.map_or(0, |(_, depth)| depth + 1);
    let width =
        ((ui.available_width() + 8.) / (r.levels.len() - skip).max(1) as f32 - 8.).max(213.);
    let height = (ui.ctx().content_rect().height() * 0.32).clamp(185., 355.);
    ui.add_space(6.);
    egui::ScrollArea::horizontal()
        .id_salt("level_map")
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            ui.horizontal_top(|ui| {
                let mut visible = root..root + 1;
                for (depth, stats) in r.levels.iter().enumerate() {
                    if depth < skip {
                        continue;
                    }
                    visible = r.groups[visible.start].children.start
                        ..r.groups[visible.end - 1].children.end;
                    if visible.is_empty() {
                        break;
                    }
                    let grouping = |id: usize| r.groups[r.groups[id].parent].next.as_ref().unwrap();
                    let level = grouping(visible.start);
                    let mixed = visible.clone().any(|id| grouping(id) != level);
                    let focused;
                    let stats = if root == 0 && d.branches.is_empty() {
                        stats
                    } else {
                        focused = focused_stats(
                            r,
                            visible.clone(),
                            !mixed && matches!(level, Level::Lens(_)),
                        );
                        &focused
                    };
                    let first_visible = visible.start;
                    ui.allocate_ui_with_layout(
                        vec2(width, height + 64.),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(width);
                            ui.horizontal(|ui| {
                                let title = if mixed {
                                    tr!(design_by_branch)
                                } else {
                                    label(level)
                                };
                                let name = RichText::new(format!("{}. {}", depth + 1, title))
                                    .size(15.)
                                    .strong();
                                if !mixed && let Level::Lens(dim) = level {
                                    if ui
                                        .add(
                                            egui::Button::new(name.color(t.accent))
                                                .frame(false)
                                                .truncate(),
                                        )
                                        .on_hover_text(tr!(design_edit))
                                        .clicked()
                                    {
                                        edit = Some(dim.clone());
                                    }
                                } else {
                                    ui.label(name);
                                }
                                if let Some(a) = stats.marked {
                                    let bytes =
                                        visible.clone().map(|id| r.groups[id].amount.bytes).sum();
                                    ui.weak(format!(
                                        tr!(design_mark_rate),
                                        percent(a.bytes, bytes)
                                    ))
                                    .on_hover_text(format!(
                                        tr!(design_eligible),
                                        format_bytes(a.bytes),
                                        format_bytes(bytes)
                                    ));
                                }
                            });
                            let text = if stats.split == 0 {
                                tr!(design_constant).to_owned()
                            } else {
                                format!(
                                    tr!(design_splits),
                                    stats.groups, stats.split, stats.parents
                                )
                            };
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(text).weak()).truncate());
                            });
                            if r.levels.iter().any(|s| s.groups > 10) {
                                egui::ComboBox::from_id_salt(("pick", depth))
                                    .selected_text(tr!(design_pick))
                                    .show_ui(ui, |ui| {
                                        let h = ui.spacing().interact_size.y;
                                        egui::ScrollArea::vertical().max_height(220.).show_rows(
                                            ui,
                                            h,
                                            visible.len(),
                                            |ui, rows| {
                                                for i in rows {
                                                    let id = first_visible + i;
                                                    let g = &r.groups[id];
                                                    let title = format!(
                                                        "{} · {}",
                                                        super::hierarchy::title(&r.path(id)),
                                                        format_bytes(g.amount.bytes)
                                                    );
                                                    if ui.selectable_label(false, title).clicked() {
                                                        *selection = Selection::Block(id, depth);
                                                    }
                                                }
                                            },
                                        );
                                    });
                            }
                            let (area, _) =
                                ui.allocate_exact_size(vec2(width, height), Sense::hover());
                            if !ui.is_rect_visible(area) {
                                return;
                            }
                            ui.painter().rect_filled(area, 3., t.surface_hi);

                            let mut small = 0;
                            let y = |n: u64| {
                                area.top()
                                    + area.height()
                                        * (n as f64 / r.groups[root].amount.bytes as f64) as f32
                            };
                            for id in visible.clone() {
                                let g = &r.groups[id];
                                let level = grouping(id);
                                let offset = g.offset - r.groups[root].offset;
                                let top = y(offset);
                                if id != first_visible
                                    && r.groups[id - 1].parent != g.parent
                                    && offset != 0
                                {
                                    ui.painter().hline(
                                        area.x_range(),
                                        top,
                                        Stroke::new(3., t.text_dim),
                                    );
                                }

                                let rect = Rect::from_min_max(
                                    pos2(area.left(), top),
                                    pos2(area.right(), y(offset + g.amount.bytes)),
                                );
                                if rect.height() < 2. {
                                    small += 1;
                                    continue;
                                }
                                let rect = rect.shrink2(vec2(0., 1.));
                                let key = Selection::Block(id, depth);
                                let mut name = group_name(level, g.key.as_deref());
                                if mixed {
                                    name = format!("{} · {name}", label(level));
                                }
                                let color = if g.key.is_some() {
                                    t.key_color(&format!("{}:{name}", label(level)), 0)
                                } else {
                                    t.neutral
                                };
                                let response = ui.interact(
                                    rect,
                                    ui.scope_id().with(("block", id)),
                                    Sense::click(),
                                );
                                let related = if let Selection::Block(chosen, _) = *selection {
                                    let other = &r.groups[chosen].members;
                                    other.contains(&g.members.start)
                                        || g.members.contains(&other.start)
                                } else {
                                    true
                                };
                                let fill = lerp_color(
                                    t.surface,
                                    color,
                                    if *selection == key {
                                        0.50
                                    } else if response.hovered() {
                                        0.40
                                    } else if related {
                                        0.28
                                    } else {
                                        0.08
                                    },
                                );
                                ui.painter().rect_filled(rect, 4., fill);
                                if g.key.is_none() {
                                    hatch(ui, rect, lerp_color(fill, t.text, 0.07));
                                }
                                if *selection == key {
                                    ui.painter().rect_stroke(
                                        rect,
                                        4.,
                                        Stroke::new(2., t.accent),
                                        StrokeKind::Inside,
                                    );
                                }
                                let parent = r.groups[g.parent].amount;
                                let detail = format!(
                                    tr!(design_parent),
                                    amount(g.amount),
                                    percent(g.amount.bytes, parent.bytes)
                                );
                                if rect.height() >= 18. {
                                    let painter = ui.painter().with_clip_rect(
                                        rect.shrink2(vec2(7., 0.)).intersect(ui.clip_rect()),
                                    );
                                    let point = pos2(rect.left() + 10., rect.center().y);
                                    let tall = rect.height() >= 43.;
                                    let title = if tall {
                                        name.clone()
                                    } else {
                                        format!("{name}   {}", format_bytes(g.amount.bytes))
                                    };
                                    painter.text(
                                        point - vec2(0., if tall { 10. } else { 0. }),
                                        Align2::LEFT_CENTER,
                                        title,
                                        FontId::proportional(14.),
                                        t.text,
                                    );
                                    if tall {
                                        painter.text(
                                            point + vec2(0., 10.),
                                            Align2::LEFT_CENTER,
                                            &detail,
                                            FontId::proportional(12.),
                                            t.text,
                                        );
                                    }
                                } else {
                                    small += 1;
                                }
                                if response
                                    .on_hover_text(format!(
                                        "{name}\n{detail}\n{}",
                                        share(
                                            g.amount,
                                            r.groups[0].amount,
                                            tr!(design_selected_basis)
                                        )
                                    ))
                                    .clicked()
                                {
                                    selection.toggle(key);
                                }
                            }
                            if small > 0 {
                                ui.weak(format!(tr!(design_small), small));
                            }
                        },
                    );
                }
            });
        });
    ui.horizontal_wrapped(|ui| {
        if let Selection::Block(id, depth) = *selection
            && !r.groups[id].children.is_empty()
            && ui.button(tr!(design_focus)).clicked()
        {
            focus = Some((id, depth));
            *selection = Selection::None;
        }
        ui.weak(tr!(design_map_hint));
    });
    ui.data_mut(|memory| {
        if let Some(pair) = focus {
            memory.insert_temp(focus_id, pair);
        } else {
            memory.remove::<(usize, usize)>(focus_id);
        }
    });

    edit
}

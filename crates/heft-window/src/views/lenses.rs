use crate::state::{DragPatternMode, HostRuntimeState, LensDragPayload, LensStudioState};
use crate::views::why::rule_story;
use egui::{self, CornerRadius, RichText, Sense, Stroke, Ui, Vec2};
use heft_core::Resource;
use heft_core::format::{collapse_home, format_bytes};
use heft_lenses::{LensConfig, LensEngine};
use heft_ui::tr;
use heft_ui::{
    IconKind, PillStyle, Theme, badge, card, cr, icon_pill_button, note_label, pill_button,
    rounded_hgradient, with_alpha,
};

pub enum LensesStudioAction {
    None,
    ConfigUpdated,
    SaveConfig,
    RecomputeAudit,
    OpenNewDimensionModal,
    OpenAddRuleModal {
        dimension_idx: usize,
        prefill_pattern: String,
    },
    AssignPathToMark {
        dimension: String,
        mark: String,
        pattern: String,
    },
}

pub fn render_lenses_studio(
    ui: &mut Ui,
    studio: &mut LensStudioState,
    lens_cfg: &mut LensConfig,
    engine: &LensEngine,
    host: &HostRuntimeState,
    theme: &Theme,
) -> LensesStudioAction {
    let mut action = LensesStudioAction::None;

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(tr!(multi_lens_studio))
                .size(16.0)
                .strong()
                .color(theme.text),
        );
        badge(
            ui,
            &format!(
                tr!(dimensions_saved_views_fmt),
                lens_cfg.dimensions.len(),
                lens_cfg.views.len()
            ),
            theme.surface_hi,
            theme.text_dim,
        );
        if studio.dirty {
            badge(
                ui,
                tr!(unsaved_changes),
                with_alpha(theme.warn, 0.24),
                theme.warn,
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if pill_button(
                ui,
                ui.scope_id().with("save_lens_cfg_btn"),
                tr!(save_rules_yaml),
                false,
                PillStyle::Primary,
                theme,
            )
            .clicked()
            {
                action = LensesStudioAction::SaveConfig;
            }
            if host.scan.tree().is_some()
                && pill_button(
                    ui,
                    ui.scope_id().with("re_audit_btn"),
                    tr!(re_audit_scan),
                    false,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
            {
                action = LensesStudioAction::RecomputeAudit;
            }
        });
    });
    ui.add_space(6.0);

    let avail = ui.available_size();
    let col_w = ((avail.x - 24.0) / 3.0).max(220.0);

    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(col_w, avail.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                card(ui, theme, |ui| {
                    ui.label(
                        RichText::new(tr!(dimensions))
                            .size(13.5)
                            .strong()
                            .color(theme.text),
                    );
                    ui.separator();

                    let mut remove_dim = None;
                    egui::ScrollArea::vertical()
                        .id_salt("lens_dim_list")
                        .max_height((avail.y - 180.0).max(160.0))
                        .show(ui, |ui| {
                            for (idx, dim) in lens_cfg.dimensions.iter().enumerate() {
                                let selected = studio.selected_dim_idx == idx;
                                ui.horizontal(|ui| {
                                    if ui
                                        .selectable_label(
                                            selected,
                                            RichText::new(&dim.dimension)
                                                .size(12.5)
                                                .color(theme.text),
                                        )
                                        .clicked()
                                    {
                                        studio.selected_dim_idx = idx;
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if lens_cfg.dimensions.len() > 1
                                                && ui.small_button("×").clicked()
                                            {
                                                remove_dim = Some(idx);
                                            }
                                            if dim.derive.is_some() {
                                                badge(
                                                    ui,
                                                    "derived",
                                                    with_alpha(theme.accent2, 0.22),
                                                    theme.accent2,
                                                );
                                            }
                                        },
                                    );
                                });
                            }
                        });

                    if let Some(rm) = remove_dim {
                        lens_cfg.remove_dimension(rm);
                        studio.selected_dim_idx = studio
                            .selected_dim_idx
                            .min(lens_cfg.dimensions.len().saturating_sub(1));
                        studio.dirty = true;
                        action = LensesStudioAction::ConfigUpdated;
                    }

                    ui.separator();
                    if icon_pill_button(
                        ui,
                        ui.scope_id().with("add_dim_btn"),
                        IconKind::Plus,
                        tr!(new_dimension),
                        false,
                        PillStyle::Subtle,
                        theme,
                    )
                    .clicked()
                    {
                        action = LensesStudioAction::OpenNewDimensionModal;
                    }
                });
            },
        );

        ui.allocate_ui_with_layout(
            Vec2::new(col_w, avail.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                card(ui, theme, |ui| {
                    if let Some(dim) = lens_cfg.dimensions.get_mut(studio.selected_dim_idx) {
                        let active_dim_name = dim.dimension.clone();
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(tr!(categories_rules_fmt), dim.dimension))
                                    .size(13.5)
                                    .strong()
                                    .color(theme.text),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let next_mode = match studio.drag_pattern_mode {
                                        DragPatternMode::ExactPath => DragPatternMode::FolderGlob,
                                        DragPatternMode::FolderGlob => DragPatternMode::ExactPath,
                                    };
                                    if pill_button(
                                        ui,
                                        ui.scope_id().with("studio_drag_pat_mode"),
                                        studio.drag_pattern_mode.label(),
                                        false,
                                        PillStyle::Subtle,
                                        theme,
                                    )
                                    .on_hover_text(tr!(
                                        pattern_style_created_when_dropping_an_unmarked_item
                                    ))
                                    .clicked()
                                    {
                                        studio.drag_pattern_mode = next_mode;
                                    }
                                },
                            );
                        });
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut dim.policy.question)
                                    .hint_text(tr!(dimension_question))
                                    .desired_width(f32::INFINITY),
                            )
                            .changed()
                        {
                            studio.dirty = true;
                        }

                        ui.horizontal(|ui| {
                            for resource in Resource::ALL {
                                let mut has = dim.policy.resources.contains(&resource);
                                if ui.checkbox(&mut has, resource.label()).changed() {
                                    if has {
                                        dim.policy.resources.push(resource);
                                    } else {
                                        dim.policy.resources.retain(|r| *r != resource);
                                    }
                                    studio.dirty = true;
                                    action = LensesStudioAction::ConfigUpdated;
                                }
                            }
                        });
                        let of_processes =
                            Resource::OF_PROCESSES.iter().any(|&r| dim.applies_to(r));
                        if of_processes
                            && ui
                                .checkbox(&mut dim.policy.from_parent, tr!(from_parent))
                                .on_hover_text(tr!(from_parent_hint))
                                .changed()
                        {
                            studio.dirty = true;
                            action = LensesStudioAction::ConfigUpdated;
                        }
                        ui.separator();

                        egui::ScrollArea::vertical()
                            .id_salt("lens_marks_editor")
                            .max_height((avail.y - 250.0).max(160.0))
                            .show(ui, |ui| {
                                let mut remove_rule: Option<(String, usize)> = None;
                                let mut remove_mark: Option<String> = None;

                                let mark_names: Vec<String> = dim.marks.keys().cloned().collect();
                                for mark in mark_names {
                                    let patterns =
                                        dim.marks.get(&mark).cloned().unwrap_or_default();
                                    let col = theme.key_color(&mark, 0);
                                    let drop_frame = egui::Frame::new()
                                        .fill(with_alpha(theme.bg_bottom, 0.55))
                                        .stroke(Stroke::new(1.0_f32, with_alpha(col, 0.35)))
                                        .corner_radius(cr(8.0))
                                        .inner_margin(egui::Margin::same(8));
                                    let (zone_resp, dropped) = ui
                                        .dnd_drop_zone::<LensDragPayload, _>(drop_frame, |ui| {
                                            ui.horizontal(|ui| {
                                                badge(ui, &mark, with_alpha(col, 0.25), theme.text);
                                                if egui::DragAndDrop::has_payload_of_type::<
                                                    LensDragPayload,
                                                >(
                                                    ui.ctx()
                                                ) {
                                                    ui.label(
                                                        RichText::new(tr!(drop_here))
                                                            .size(10.5)
                                                            .color(theme.accent),
                                                    );
                                                }
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if ui.small_button(tr!(mark)).clicked() {
                                                            remove_mark = Some(mark.clone());
                                                        }
                                                    },
                                                );
                                            });
                                            for (p_idx, pat) in patterns.iter().enumerate() {
                                                ui.horizontal(|ui| {
                                                    ui.add_space(6.0);
                                                    ui.label(
                                                        RichText::new(pat)
                                                            .monospace()
                                                            .size(11.0)
                                                            .color(theme.text_dim),
                                                    );
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            if ui.small_button("×").clicked() {
                                                                remove_rule =
                                                                    Some((mark.clone(), p_idx));
                                                            }
                                                        },
                                                    );
                                                });
                                            }
                                        });
                                    if zone_resp
                                        .response
                                        .dnd_hover_payload::<LensDragPayload>()
                                        .is_some()
                                    {
                                        ui.painter().rect_stroke(
                                            zone_resp.response.rect,
                                            CornerRadius::same(8),
                                            Stroke::new(2.0_f32, theme.accent),
                                            egui::StrokeKind::Inside,
                                        );
                                    }
                                    if let Some(payload) = dropped {
                                        action = LensesStudioAction::AssignPathToMark {
                                            dimension: active_dim_name.clone(),
                                            mark: mark.clone(),
                                            pattern: payload.pattern_for(studio.drag_pattern_mode),
                                        };
                                    }
                                    ui.add_space(5.0);
                                }

                                let new_zone_frame = egui::Frame::new()
                                    .fill(with_alpha(theme.accent, 0.08))
                                    .stroke(Stroke::new(1.0_f32, with_alpha(theme.accent, 0.45)))
                                    .corner_radius(cr(8.0))
                                    .inner_margin(egui::Margin::same(8));
                                let (new_zone_resp, new_dropped) = ui
                                    .dnd_drop_zone::<LensDragPayload, _>(new_zone_frame, |ui| {
                                        ui.label(
                                            RichText::new(tr!(
                                                drop_unmarked_item_here_to_create_category
                                            ))
                                            .size(11.0)
                                            .color(theme.accent),
                                        );
                                    });
                                if new_zone_resp
                                    .response
                                    .dnd_hover_payload::<LensDragPayload>()
                                    .is_some()
                                {
                                    ui.painter().rect_stroke(
                                        new_zone_resp.response.rect,
                                        CornerRadius::same(8),
                                        Stroke::new(2.0_f32, theme.accent),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                                if let Some(payload) = new_dropped {
                                    action = LensesStudioAction::AssignPathToMark {
                                        dimension: active_dim_name.clone(),
                                        mark: payload.suggested_mark_name(),
                                        pattern: payload.pattern_for(studio.drag_pattern_mode),
                                    };
                                }

                                if let Some((m, idx)) = remove_rule
                                    && let Some(vec) = dim.marks.get_mut(&m)
                                {
                                    vec.remove(idx);
                                    studio.dirty = true;
                                    action = LensesStudioAction::ConfigUpdated;
                                }
                                if let Some(m) = remove_mark {
                                    dim.marks.remove(&m);
                                    studio.dirty = true;
                                    action = LensesStudioAction::ConfigUpdated;
                                }

                                if !dim.each.is_empty() {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(tr!(dynamic_each_child_rules))
                                            .size(11.5)
                                            .strong()
                                            .color(theme.accent),
                                    );
                                    let mut rm_each = None;
                                    for (idx, pat) in dim.each.iter().enumerate() {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(pat).monospace().size(11.5));
                                            if ui.small_button("×").clicked() {
                                                rm_each = Some(idx);
                                            }
                                        });
                                    }
                                    if let Some(idx) = rm_each {
                                        dim.each.remove(idx);
                                        studio.dirty = true;
                                        action = LensesStudioAction::ConfigUpdated;
                                    }
                                }

                                if !dim.notes.is_empty() {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(tr!(notes))
                                            .size(11.5)
                                            .strong()
                                            .color(theme.accent),
                                    );
                                    let mut removed = None;
                                    for (rule, text) in &dim.notes {
                                        ui.horizontal(|ui| {
                                            ui.label(RichText::new(rule).monospace().size(11.5));
                                            if ui.small_button("×").clicked() {
                                                removed = Some(rule.clone());
                                            }
                                        });
                                        note_label(ui, text, theme);
                                    }
                                    if let Some(rule) = removed {
                                        dim.notes.remove(&rule);
                                        studio.dirty = true;
                                        action = LensesStudioAction::ConfigUpdated;
                                    }
                                }

                                if let Some(ref mut derive) = dim.derive {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(format!(tr!(derived_from_fmt), derive.from))
                                            .size(11.5)
                                            .strong()
                                            .color(theme.accent2),
                                    );
                                    for (from_m, to_m) in &derive.map {
                                        ui.label(
                                            RichText::new(format!("  {from_m} → {to_m}"))
                                                .size(11.5)
                                                .color(theme.text_dim),
                                        );
                                    }
                                }
                            });

                        ui.separator();
                        if icon_pill_button(
                            ui,
                            ui.scope_id().with("add_rule_modal_btn"),
                            IconKind::Plus,
                            tr!(add_rule),
                            false,
                            PillStyle::Primary,
                            theme,
                        )
                        .clicked()
                        {
                            action = LensesStudioAction::OpenAddRuleModal {
                                dimension_idx: studio.selected_dim_idx,
                                prefill_pattern: String::new(),
                            };
                        }
                    }
                });
            },
        );

        ui.allocate_ui_with_layout(
            Vec2::new(col_w, avail.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                card(ui, theme, |ui| {
                    ui.label(
                        RichText::new(tr!(coverage_audit_rule_tester))
                            .size(13.5)
                            .strong()
                            .color(theme.text),
                    );
                    ui.separator();

                    ui.add(
                        egui::TextEdit::singleline(&mut studio.test_path_input)
                            .hint_text(tr!(test_any_path_e_g_repos_heft_target))
                            .desired_width(f32::INFINITY),
                    );
                    if !studio.test_path_input.trim().is_empty() {
                        let expanded = heft_core::format::expand_home(
                            studio.test_path_input.trim(),
                            &engine.config().home,
                        );
                        let rows = engine.explain_path(&expanded);
                        egui::Frame::new()
                            .fill(theme.bg_bottom)
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin::same(8))
                            .show(ui, |ui| {
                                for r in rows {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("{}:", r.dimension))
                                                .size(11.5)
                                                .strong()
                                                .color(theme.text_dim),
                                        );
                                        if let Some(m) = &r.mark {
                                            badge(
                                                ui,
                                                m,
                                                with_alpha(theme.accent, 0.25),
                                                theme.text,
                                            );
                                        } else {
                                            ui.label(
                                                RichText::new(tr!(unmarked))
                                                    .size(11.0)
                                                    .color(theme.text_faint),
                                            );
                                        }
                                    });
                                    rule_story(ui, &r, &engine.config().home, theme);
                                }
                            });
                    }

                    ui.add_space(8.0);

                    if let Some(audit) = host.scan.audit() {
                        let overall_pct = if audit.total_bytes == 0 {
                            0.0
                        } else {
                            audit.any_marked_bytes as f64 / audit.total_bytes as f64 * 100.0
                        };
                        ui.label(
                            RichText::new(format!(
                                tr!(overall_coverage_fmt),
                                overall_pct,
                                format_bytes(audit.any_marked_bytes),
                                format_bytes(audit.total_bytes)
                            ))
                            .size(12.0)
                            .strong()
                            .color(theme.accent),
                        );

                        egui::ScrollArea::vertical()
                            .id_salt("lens_audit_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if let Some(sel_dim) =
                                    lens_cfg.dimensions.get(studio.selected_dim_idx)
                                    && let Some(sel_cov) = audit
                                        .dimensions
                                        .iter()
                                        .find(|d| d.dimension == sel_dim.dimension)
                                    && !sel_cov.top_gaps.is_empty()
                                {
                                    egui::Frame::new()
                                        .fill(with_alpha(theme.warn, 0.08))
                                        .stroke(Stroke::new(1.0_f32, with_alpha(theme.warn, 0.35)))
                                        .corner_radius(cr(8.0))
                                        .inner_margin(egui::Margin::same(8))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    tr!(unmarked_for_drag_onto_a_category_fmt),
                                                    sel_cov.dimension
                                                ))
                                                .size(12.0)
                                                .strong()
                                                .color(theme.warn),
                                            );
                                            ui.add_space(4.0);
                                            for gap in sel_cov.top_gaps.iter().take(12) {
                                                let collapsed =
                                                    collapse_home(&gap.path, &lens_cfg.home);
                                                let lbl = gap
                                                    .path
                                                    .rsplit('/')
                                                    .next()
                                                    .unwrap_or(&gap.path)
                                                    .to_string();
                                                let drag_resp = ui
                                                    .horizontal(|ui| {
                                                        let handle = ui.add(
                                                            egui::Label::new(
                                                                RichText::new("⋮⋮")
                                                                    .size(12.0)
                                                                    .strong()
                                                                    .color(theme.accent),
                                                            )
                                                            .sense(Sense::click_and_drag()),
                                                        );
                                                        let item_lbl = ui.add(
                                                            egui::Label::new(
                                                                RichText::new(format!(
                                                                    "{} · {}",
                                                                    format_bytes(gap.bytes),
                                                                    collapsed
                                                                ))
                                                                .size(11.0)
                                                                .color(theme.text),
                                                            )
                                                            .sense(Sense::click_and_drag()),
                                                        );
                                                        handle.union(item_lbl)
                                                    })
                                                    .inner;
                                                if drag_resp.hovered() {
                                                    ui.ctx()
                                                        .set_cursor_icon(egui::CursorIcon::Grab);
                                                }
                                                if drag_resp.drag_started() {
                                                    drag_resp.dnd_set_drag_payload(
                                                        LensDragPayload {
                                                            path: gap.path.clone(),
                                                            collapsed_path: collapsed.clone(),
                                                            label: lbl,
                                                            bytes: gap.bytes,
                                                            source_dimension: Some(
                                                                sel_cov.dimension.clone(),
                                                            ),
                                                        },
                                                    );
                                                }
                                                if drag_resp.clicked() {
                                                    action = LensesStudioAction::OpenAddRuleModal {
                                                        dimension_idx: studio.selected_dim_idx,
                                                        prefill_pattern: collapsed,
                                                    };
                                                }
                                            }
                                        });
                                    ui.add_space(6.0);
                                }

                                for dim_cov in &audit.dimensions {
                                    let frac = if dim_cov.total_bytes == 0 {
                                        0.0
                                    } else {
                                        (dim_cov.covered_bytes as f64 / dim_cov.total_bytes as f64)
                                            .clamp(0.0, 1.0)
                                            as f32
                                    };
                                    ui.add_space(4.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&dim_cov.dimension).size(12.0).strong(),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "{:.0}% ({})",
                                                        frac * 100.0,
                                                        format_bytes(dim_cov.covered_bytes)
                                                    ))
                                                    .size(11.5)
                                                    .color(theme.text_dim),
                                                );
                                            },
                                        );
                                    });
                                    let (bar_r, _) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width().max(40.0), 6.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(bar_r, 3.0, theme.bg_bottom);
                                    if frac > 0.0 {
                                        let fill = egui::Rect::from_min_size(
                                            bar_r.min,
                                            Vec2::new(bar_r.width() * frac, bar_r.height()),
                                        );
                                        rounded_hgradient(
                                            ui.painter(),
                                            fill,
                                            3.0,
                                            theme.accent,
                                            theme.accent2,
                                        );
                                    }

                                    if !dim_cov.top_gaps.is_empty() {
                                        egui::CollapsingHeader::new(format!(
                                            tr!(top_gaps_fmt),
                                            dim_cov.top_gaps.len()
                                        ))
                                        .id_salt(("gaps", &dim_cov.dimension))
                                        .show(ui, |ui| {
                                            for gap in dim_cov.top_gaps.iter().take(8) {
                                                ui.horizontal(|ui| {
                                                    let collapsed =
                                                        collapse_home(&gap.path, &lens_cfg.home);
                                                    let lbl = gap
                                                        .path
                                                        .rsplit('/')
                                                        .next()
                                                        .unwrap_or(&gap.path)
                                                        .to_string();
                                                    let r = ui.add(
                                                        egui::Label::new(
                                                            RichText::new(format!(
                                                                "⋮⋮ {} · {}",
                                                                format_bytes(gap.bytes),
                                                                collapsed
                                                            ))
                                                            .size(11.0)
                                                            .color(theme.text_dim),
                                                        )
                                                        .sense(Sense::click_and_drag()),
                                                    );
                                                    if r.hovered() {
                                                        ui.ctx().set_cursor_icon(
                                                            egui::CursorIcon::Grab,
                                                        );
                                                    }
                                                    if r.drag_started() {
                                                        r.dnd_set_drag_payload(LensDragPayload {
                                                            path: gap.path.clone(),
                                                            collapsed_path: collapsed.clone(),
                                                            label: lbl,
                                                            bytes: gap.bytes,
                                                            source_dimension: Some(
                                                                dim_cov.dimension.clone(),
                                                            ),
                                                        });
                                                    }
                                                    if ui.small_button(tr!(use)).clicked() {
                                                        let target_idx = lens_cfg
                                                            .dimensions
                                                            .iter()
                                                            .position(|d| {
                                                                d.dimension == dim_cov.dimension
                                                            })
                                                            .unwrap_or(studio.selected_dim_idx);
                                                        studio.selected_dim_idx = target_idx;
                                                        action =
                                                            LensesStudioAction::OpenAddRuleModal {
                                                                dimension_idx: target_idx,
                                                                prefill_pattern: collapsed,
                                                            };
                                                    }
                                                });
                                            }
                                        });
                                    }
                                }

                                if !audit.conflicts.is_empty() {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(format!(
                                            tr!(rule_conflicts_fmt),
                                            audit.conflicts.len()
                                        ))
                                        .size(12.0)
                                        .strong()
                                        .color(theme.warn),
                                    );
                                    for c in audit.conflicts.iter().take(8) {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} @ {} → {:?}",
                                                c.dimension, c.path, c.marks
                                            ))
                                            .size(11.0)
                                            .color(theme.text_dim),
                                        );
                                    }
                                }
                            });
                    } else {
                        ui.label(
                            RichText::new(tr!(run_a_disk_scan_first_to_inspect_coverage))
                                .size(12.0)
                                .color(theme.text_dim),
                        );
                    }
                });
            },
        );
    });

    action
}

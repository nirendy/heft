use heft_ui::tr;
pub struct DiskFocus<'a> {
    pub vtree: &'a VirtualTree,
    pub focus_vid: VirtualNodeId,
    pub free_bytes: u64,
    pub scanning: bool,
}
pub struct DiskPanel<'a> {
    pub vtree: &'a VirtualTree,
    pub focus_vid: VirtualNodeId,
    pub host: &'a HostRuntimeState,
    pub engine: &'a LensEngine,
    pub free_bytes: u64,
    pub scanning: bool,
    pub compact_split: bool,
    pub is_secondary: bool,
}
pub struct ExplorerSource<'a> {
    pub vtree: &'a VirtualTree,
    pub focus_vid: VirtualNodeId,
    pub disk_tree: Option<&'a std::sync::Arc<heft_core::tree::DiskTree>>,
}
use crate::state::{
    DiskViewMode, DragPatternMode, ExplorerSort, HostRuntimeState, LensDragPayload, PaneState,
    RouteMode, ensure_node_expanded_from_disk,
};
use egui::{
    self, Align2, CornerRadius, CursorIcon, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, Ui,
    Vec2,
};
use heft_core::format::{collapse_home, format_bytes};
use heft_core::safety::evaluate_path_safety;
use heft_core::tree::{VirtualNodeId, VirtualNodeKind, VirtualTree};
use heft_lenses::LensEngine;
use heft_ui::{
    IconKind, PillStyle, Theme, address_key, capacity_meter, cr, icon_pill_button, lerp_color,
    paint_sunburst, paint_treemap, pill_button, rounded_hgradient, truncate_text, with_alpha,
};

pub enum DiskViewAction {
    None,
    CollectPath {
        path: String,
        bytes: u64,
    },
    StartScan(String),
    CancelScan,
    AssignPathToMark {
        dimension: String,
        mark: String,
        pattern: String,
    },
}

pub fn render_disk_view(
    ui: &mut Ui,
    pane: &mut PaneState,
    host: &HostRuntimeState,
    engine: &LensEngine,
    theme: &Theme,
) -> DiskViewAction {
    let mut action = DiskViewAction::None;

    let reclaimable: u64 = host.cleanables.iter().map(|c| c.bytes).sum();
    let latest_snap = host.telemetry_history.latest();
    let matched_vol = latest_snap.and_then(|snap| {
        snap.volumes
            .iter()
            .filter(|v| pane.scan_path_input.starts_with(&v.mount_point))
            .max_by_key(|v| v.mount_point.len())
            .or_else(|| snap.volumes.first())
    });

    ui.horizontal(|ui| {
        for (mode, label) in [
            (DiskViewMode::Sunburst, tr!(sunburst)),
            (DiskViewMode::Treemap, tr!(treemap)),
            (DiskViewMode::Explorer, tr!(explorer)),
        ] {
            if pill_button(
                ui,
                ui.scope_id().with(("disk_mode", label)),
                label,
                pane.disk_view_mode == mode,
                PillStyle::Subtle,
                theme,
            )
            .clicked()
            {
                pane.disk_view_mode = mode;
            }
        }

        ui.separator();
        if icon_pill_button(
            ui,
            ui.scope_id().with("disk_inpage_split"),
            IconKind::Split,
            tr!(split),
            pane.disk_split_enabled,
            PillStyle::Subtle,
            theme,
        )
        .on_hover_text(tr!(compare_two_disk_visualizations_side_by_side_cmd))
        .clicked()
        {
            pane.toggle_disk_split();
        }
        if pane.disk_split_enabled {
            ui.label(RichText::new(tr!(vs)).size(11.0).color(theme.text_faint));
            for (mode, label) in [
                (DiskViewMode::Sunburst, tr!(sunburst)),
                (DiskViewMode::Treemap, tr!(treemap)),
                (DiskViewMode::Explorer, tr!(explorer)),
            ] {
                if pill_button(
                    ui,
                    ui.scope_id().with(("disk_split_sec", label)),
                    label,
                    pane.disk_split_secondary == mode,
                    PillStyle::Ghost,
                    theme,
                )
                .clicked()
                {
                    pane.disk_split_secondary = mode;
                }
            }
        }

        ui.separator();
        let search_resp = ui.add(
            egui::TextEdit::singleline(&mut pane.search_filter)
                .hint_text(tr!(filter_items))
                .desired_width(180.0),
        );
        if pane.focus_search_requested {
            search_resp.request_focus();
            pane.focus_search_requested = false;
        }

        if let Some(ref tree) = host.disk_tree {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!(
                        tr!(files_fmt_2),
                        format_bytes(tree.total_bytes()),
                        tree.total_files(),
                        if !host.scan_used_agent {
                            tr!(posix_du_mode)
                        } else {
                            ""
                        }
                    ))
                    .size(12.0)
                    .color(theme.text_dim),
                );
            });
        }
    });

    if let Some(vol) = matched_vol {
        ui.add_space(4.0);
        capacity_meter(
            ui,
            vol.used_bytes,
            vol.total_bytes,
            reclaimable,
            &format!(tr!(volume_fmt), vol.name, vol.mount_point),
            theme,
        );
    }

    ui.add_space(6.0);

    if let Some(ref err) = host.last_error {
        egui::Frame::new()
            .fill(with_alpha(theme.danger, 0.16))
            .stroke(Stroke::new(1.0_f32, theme.danger))
            .corner_radius(cr(8.0))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(tr!(scan_error_fmt_2), err = err))
                        .size(12.0)
                        .color(theme.danger),
                );
            });
        ui.add_space(6.0);
    }

    let scanning = host.scan.running();

    let (scan_files, scan_bytes, scan_cur) = host.scan.progress();

    if scanning && pane.virtual_tree.is_some() {
        egui::Frame::new()
            .fill(with_alpha(theme.accent, 0.12))
            .stroke(Stroke::new(1.0_f32, with_alpha(theme.accent, 0.5)))
            .corner_radius(cr(8.0))
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(format!(
                            tr!(scanning_live_files_fmt),
                            format_bytes(scan_bytes),
                            if scan_cur.is_empty() {
                                String::new()
                            } else {
                                format!("— {scan_cur}")
                            },
                            scan_files = scan_files
                        ))
                        .size(12.0)
                        .color(theme.text),
                    );
                });
            });
        ui.add_space(6.0);
    }

    if pane.virtual_tree.is_none() {
        egui::Frame::new()
            .fill(theme.surface)
            .stroke(Stroke::new(1.0_f32, theme.stroke))
            .corner_radius(cr(12.0))
            .inner_margin(egui::Margin::same(28))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(20.0);
                    if scanning {
                        ui.spinner();
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(format!(tr!(scanning_fmt), pane.scan_path_input))
                                .size(17.0)
                                .strong()
                                .color(theme.text),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                tr!(files_indexed_so_far_fmt),
                                format_bytes(scan_bytes),
                                scan_files = scan_files
                            ))
                            .size(13.0)
                            .color(theme.accent),
                        );
                        if !scan_cur.is_empty() {
                            ui.add_space(4.0);
                            ui.label(RichText::new(&scan_cur).size(11.5).color(theme.text_dim));
                        }
                        ui.add_space(14.0);
                        if pill_button(
                            ui,
                            ui.scope_id().with("cancel_scan_card_btn"),
                            tr!(cancel_scan),
                            false,
                            PillStyle::Danger,
                            theme,
                        )
                        .clicked()
                        {
                            action = DiskViewAction::CancelScan;
                        }
                    } else {
                        ui.label(
                            RichText::new(tr!(ready_to_scan_storage))
                                .size(18.0)
                                .strong()
                                .color(theme.text),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                tr!(click_scan_to_index_and_explore_via_path_fmt),
                                pane.scan_path_input
                            ))
                            .color(theme.text_dim),
                        );
                        ui.add_space(14.0);
                        if pill_button(
                            ui,
                            ui.scope_id().with("empty_scan_cta"),
                            tr!(scan_now),
                            false,
                            PillStyle::Primary,
                            theme,
                        )
                        .clicked()
                        {
                            action = DiskViewAction::StartScan(pane.scan_path_input.clone());
                        }
                    }
                    ui.add_space(20.0);
                });
            });
        return action;
    }

    let focus_vid = {
        let vt = pane.virtual_tree.as_ref().unwrap();
        if pane.current_vid < vt.nodes.len() {
            pane.current_vid
        } else {
            0
        }
    };
    ensure_node_expanded_from_disk(pane, focus_vid, host.disk_tree.as_ref());

    let vtree = pane.virtual_tree.as_ref().unwrap().clone();

    if let RouteMode::Lens(ref route) = pane.route_mode {
        let chain = vtree.path_to_root(focus_vid);
        let unmarked_dim = chain.iter().rev().find_map(|&vid| {
            if let VirtualNodeKind::DimensionBucket {
                dimension,
                mark: None,
            } = &vtree.nodes[vid].kind
            {
                Some(dimension.clone())
            } else {
                None
            }
        });
        let active_dim = unmarked_dim
            .clone()
            .or_else(|| route.arrange.first().cloned());
        let is_dragging = egui::DragAndDrop::has_payload_of_type::<LensDragPayload>(ui.ctx());
        if let Some(dim_name) = active_dim
            && (unmarked_dim.is_some() || is_dragging)
            && let Some(dim_def) = engine
                .config()
                .dimensions
                .iter()
                .find(|d| d.dimension == dim_name)
        {
            egui::Frame::new()
                .fill(with_alpha(theme.surface, 0.85))
                .stroke(Stroke::new(
                    1.0_f32,
                    if is_dragging {
                        theme.accent
                    } else {
                        theme.stroke
                    },
                ))
                .corner_radius(cr(8.0))
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(tr!(categorize_into_fmt), dim_def.dimension))
                                .size(11.5)
                                .strong()
                                .color(if is_dragging {
                                    theme.accent
                                } else {
                                    theme.text_dim
                                }),
                        );
                        ui.label(
                            RichText::new(tr!(drag_items_from_explorer_list_onto_a_category))
                                .size(10.5)
                                .color(theme.text_faint),
                        );
                        for mark in dim_def.marks.keys() {
                            let col = theme.key_color(mark, 0);
                            let chip = egui::Frame::new()
                                .fill(with_alpha(col, 0.18))
                                .stroke(Stroke::new(1.0_f32, with_alpha(col, 0.45)))
                                .corner_radius(cr(6.0))
                                .inner_margin(egui::Margin::symmetric(8, 3));
                            let (zr, dropped) =
                                ui.dnd_drop_zone::<LensDragPayload, _>(chip, |ui| {
                                    ui.label(RichText::new(mark).size(11.0).color(theme.text));
                                });
                            if zr.response.dnd_hover_payload::<LensDragPayload>().is_some() {
                                ui.painter().rect_stroke(
                                    zr.response.rect,
                                    CornerRadius::same(6),
                                    Stroke::new(2.0_f32, theme.accent),
                                    egui::StrokeKind::Inside,
                                );
                            }
                            if let Some(payload) = dropped {
                                let pat = payload.pattern_for(DragPatternMode::ExactPath);
                                action = DiskViewAction::AssignPathToMark {
                                    dimension: dim_name.clone(),
                                    mark: mark.clone(),
                                    pattern: pat,
                                };
                            }
                        }

                        let new_chip = egui::Frame::new()
                            .fill(with_alpha(theme.accent, 0.12))
                            .stroke(Stroke::new(1.0_f32, with_alpha(theme.accent, 0.45)))
                            .corner_radius(cr(6.0))
                            .inner_margin(egui::Margin::symmetric(8, 3));
                        let (nzr, ndropped) =
                            ui.dnd_drop_zone::<LensDragPayload, _>(new_chip, |ui| {
                                ui.label(
                                    RichText::new(tr!(new_category))
                                        .size(11.0)
                                        .color(theme.accent),
                                );
                            });
                        if nzr
                            .response
                            .dnd_hover_payload::<LensDragPayload>()
                            .is_some()
                        {
                            ui.painter().rect_stroke(
                                nzr.response.rect,
                                CornerRadius::same(6),
                                Stroke::new(2.0_f32, theme.accent),
                                egui::StrokeKind::Inside,
                            );
                        }
                        if let Some(payload) = ndropped {
                            action = DiskViewAction::AssignPathToMark {
                                dimension: dim_name.clone(),
                                mark: payload.suggested_mark_name(),
                                pattern: payload.pattern_for(DragPatternMode::ExactPath),
                            };
                        }
                    });
                });
            ui.add_space(4.0);
        }
    }
    let is_whole_volume = host
        .disk_tree
        .as_ref()
        .zip(matched_vol)
        .is_some_and(|(t, v)| t.root_path == v.mount_point);
    let free_bytes = if focus_vid == 0 && is_whole_volume {
        matched_vol.map_or(0, |v| v.available_bytes)
    } else {
        0
    };

    let footer_h = 18.0;

    if pane.disk_split_enabled {
        let avail = ui.available_size();
        let content_h = (avail.y - footer_h - 6.0).max(240.0);
        let half_w = ((avail.x - 10.0) * 0.5).max(180.0);
        let primary_mode = pane.disk_view_mode;
        let secondary_mode = pane.disk_split_secondary;
        let mut navigate_target: Option<VirtualNodeId> = None;

        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(half_w, content_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    egui::Frame::new()
                        .fill(with_alpha(theme.surface_hi, 0.30))
                        .stroke(Stroke::new(1.0_f32, with_alpha(theme.stroke, 0.6)))
                        .corner_radius(cr(8.0))
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.push_id("disk_split_left", |ui| {
                                let (nav, act) = render_disk_viz_panel(
                                    ui,
                                    primary_mode,
                                    pane,
                                    DiskPanel {
                                        vtree: &vtree,
                                        focus_vid,
                                        host,
                                        engine,
                                        free_bytes,
                                        scanning,
                                        compact_split: true,
                                        is_secondary: false,
                                    },
                                    theme,
                                );
                                if nav.is_some() {
                                    navigate_target = nav;
                                }
                                if let Some(a) = act {
                                    action = a;
                                }
                            });
                        });
                },
            );
            ui.allocate_ui_with_layout(
                Vec2::new(half_w, content_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    egui::Frame::new()
                        .fill(with_alpha(theme.surface_hi, 0.30))
                        .stroke(Stroke::new(1.0_f32, with_alpha(theme.stroke, 0.6)))
                        .corner_radius(cr(8.0))
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.push_id("disk_split_right", |ui| {
                                let (nav, act) = render_disk_viz_panel(
                                    ui,
                                    secondary_mode,
                                    pane,
                                    DiskPanel {
                                        vtree: &vtree,
                                        focus_vid,
                                        host,
                                        engine,
                                        free_bytes,
                                        scanning,
                                        compact_split: true,
                                        is_secondary: true,
                                    },
                                    theme,
                                );
                                if nav.is_some() {
                                    navigate_target = nav;
                                }
                                if let Some(a) = act {
                                    action = a;
                                }
                            });
                        });
                },
            );
        });

        if let Some(target) = navigate_target {
            ensure_node_expanded_from_disk(pane, target, host.disk_tree.as_ref());
            pane.navigate_to(target);
        }
    } else {
        let mode = pane.disk_view_mode;
        let (nav, act) = render_disk_viz_panel(
            ui,
            mode,
            pane,
            DiskPanel {
                vtree: &vtree,
                focus_vid,
                host,
                engine,
                free_bytes,
                scanning,
                compact_split: false,
                is_secondary: false,
            },
            theme,
        );
        if let Some(a) = act {
            action = a;
        }
        if let Some(target) = nav {
            ensure_node_expanded_from_disk(pane, target, host.disk_tree.as_ref());
            pane.navigate_to(target);
        }
    }

    ui.add_space(2.0);
    ui.label(
        RichText::new(tr!(jk_move_hl_expand_up_enter_zoom_backspace_2))
            .size(10.5)
            .color(theme.text_faint),
    );

    action
}

fn render_disk_viz_panel(
    ui: &mut Ui,
    mode: DiskViewMode,
    pane: &mut PaneState,
    input: DiskPanel<'_>,
    theme: &Theme,
) -> (Option<VirtualNodeId>, Option<DiskViewAction>) {
    let DiskPanel {
        vtree,
        focus_vid,
        host,
        engine,
        free_bytes,
        scanning,
        compact_split,
        is_secondary,
    } = input;
    let mut navigate_target: Option<VirtualNodeId> = None;
    let mut action: Option<DiskViewAction> = None;
    let footer_h = if compact_split { 0.0 } else { 18.0 };

    match mode {
        DiskViewMode::Sunburst => {
            let avail = ui.available_size();
            let content_h = (avail.y - footer_h - 6.0).max(240.0);

            if compact_split {
                ui.allocate_ui_with_layout(
                    Vec2::new(avail.x, content_h),
                    egui::Layout::top_down(egui::Align::Center),
                    |ui| {
                        let (nav, act) = render_disk_sunburst(
                            ui,
                            pane,
                            DiskFocus {
                                vtree,
                                focus_vid,
                                free_bytes,
                                scanning,
                            },
                            is_secondary,
                            theme,
                        );
                        if nav.is_some() {
                            navigate_target = nav;
                        }
                        if act.is_some() {
                            action = act;
                        }
                    },
                );
            } else {
                let list_w = (avail.x * 0.35).clamp(250.0, 380.0);
                let chart_w = (avail.x - list_w - 12.0).max(220.0);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(chart_w, content_h),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            let (nav, act) = render_disk_sunburst(
                                ui,
                                pane,
                                DiskFocus {
                                    vtree,
                                    focus_vid,
                                    free_bytes,
                                    scanning,
                                },
                                is_secondary,
                                theme,
                            );
                            if nav.is_some() {
                                navigate_target = nav;
                            }
                            if act.is_some() {
                                action = act;
                            }
                        },
                    );
                    ui.allocate_ui_with_layout(
                        Vec2::new(list_w, content_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            let (nav, act) = render_side_list(
                                ui,
                                pane,
                                vtree,
                                focus_vid,
                                &engine.config().home,
                                theme,
                            );
                            if nav.is_some() {
                                navigate_target = nav;
                            }
                            if act.is_some() {
                                action = act;
                            }
                        },
                    );
                });
            }

            if !is_secondary && !ui.ctx().egui_wants_keyboard_input() {
                let kids = vtree.children_of(focus_vid);
                if !kids.is_empty() {
                    let cur_idx = pane
                        .selected_vid
                        .and_then(|sid| kids.iter().position(|&c| c == sid))
                        .unwrap_or(0);
                    ui.input(|i| {
                        if i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::J) {
                            let next = (cur_idx + 1) % kids.len();
                            let vid = kids[next];
                            pane.selected_vid = Some(vid);
                            pane.hovered_sunburst_key =
                                Some(address_key(&vtree.nodes[vid].address));
                        } else if i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::K) {
                            let prev = cur_idx.checked_sub(1).unwrap_or(kids.len() - 1);
                            let vid = kids[prev];
                            pane.selected_vid = Some(vid);
                            pane.hovered_sunburst_key =
                                Some(address_key(&vtree.nodes[vid].address));
                        } else if i.key_pressed(Key::Enter)
                            || i.key_pressed(Key::ArrowRight)
                            || i.key_pressed(Key::L)
                        {
                            let vid = kids[cur_idx];
                            let enterable = !vtree.children_of(vid).is_empty()
                                || vtree.nodes[vid].has_more_children;
                            if enterable {
                                navigate_target = Some(vid);
                            }
                        } else if i.key_pressed(Key::Backspace)
                            || i.key_pressed(Key::ArrowLeft)
                            || i.key_pressed(Key::H)
                            || i.key_pressed(Key::Escape)
                        {
                            if let Some(p) = vtree.get(focus_vid).and_then(|n| n.parent) {
                                navigate_target = Some(p);
                            }
                        } else if i.key_pressed(Key::Space) {
                            let vid = kids[cur_idx];
                            if let Some(ref p) = vtree.nodes[vid].path_hint {
                                action = Some(DiskViewAction::CollectPath {
                                    path: p.clone(),
                                    bytes: vtree.nodes[vid].size,
                                });
                            }
                        }
                    });
                }
            }
        }
        DiskViewMode::Treemap => {
            let avail = ui.available_size();
            let content_h = (avail.y - footer_h - 6.0).max(240.0);
            ui.allocate_ui_with_layout(
                Vec2::new(avail.x, content_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let anim = if is_secondary {
                        &mut pane.split_treemap_anim
                    } else {
                        &mut pane.treemap_anim
                    };
                    let inter = paint_treemap(
                        ui,
                        heft_ui::sunburst::TreeView {
                            vtree,
                            tree_version: pane.tree_version,
                            focus_vid,
                            selected_vid: pane.selected_vid,
                            free_bytes,
                            is_scanning: scanning,
                        },
                        anim,
                        pane.treemap_focus_idx,
                        theme,
                    );
                    pane.treemap_focus_idx = inter.focus_idx;
                    if let Some(fv) = inter.focused_vid {
                        pane.selected_vid = Some(fv);
                    }
                    if let Some(h) = inter.hovered_vid {
                        pane.hovered_vid = Some(h);
                    }
                    if inter.go_up
                        && let Some(parent) = vtree.get(focus_vid).and_then(|n| n.parent)
                    {
                        navigate_target = Some(parent);
                    } else if let Some(cid) = inter.clicked_vid {
                        let enterable = !vtree.children_of(cid).is_empty()
                            || vtree.get(cid).is_some_and(|n| n.has_more_children);
                        if enterable {
                            navigate_target = Some(cid);
                        } else {
                            pane.selected_vid = Some(cid);
                        }
                    }
                    if let Some(col_vid) = inter.collect_vid
                        && let Some(node) = vtree.get(col_vid)
                        && let Some(p) = &node.path_hint
                    {
                        action = Some(DiskViewAction::CollectPath {
                            path: p.clone(),
                            bytes: node.size,
                        });
                    }
                },
            );
        }
        DiskViewMode::Explorer => {
            if let Some(act) = render_explorer_tree(
                ui,
                pane,
                ExplorerSource {
                    vtree,
                    focus_vid,
                    disk_tree: host.disk_tree.as_ref(),
                },
                engine,
                &host.profile.default_scan_path(),
                theme,
            ) {
                action = Some(act);
            }
        }
    }

    (navigate_target, action)
}

fn render_disk_sunburst(
    ui: &mut Ui,
    pane: &mut PaneState,
    input: DiskFocus<'_>,
    is_secondary: bool,
    theme: &Theme,
) -> (Option<VirtualNodeId>, Option<DiskViewAction>) {
    let DiskFocus {
        vtree,
        focus_vid,
        free_bytes,
        scanning,
    } = input;
    let mut navigate_target = None;
    let mut action = None;
    let anim = if is_secondary {
        &mut pane.split_sunburst_anim
    } else {
        &mut pane.sunburst_anim
    };
    let inter = paint_sunburst(
        ui,
        heft_ui::sunburst::TreeView {
            vtree,
            tree_version: pane.tree_version,
            focus_vid,
            selected_vid: pane.selected_vid,
            free_bytes,
            is_scanning: scanning,
        },
        anim,
        pane.hovered_sunburst_key,
        theme,
    );
    pane.hovered_sunburst_key = inter.hovered_key;
    if let Some(h) = inter.hovered_vid {
        pane.hovered_vid = Some(h);
    }
    if inter.go_up
        && let Some(parent) = vtree.get(focus_vid).and_then(|n| n.parent)
    {
        navigate_target = Some(parent);
    } else if let Some(cid) = inter.clicked_vid {
        let enterable = !vtree.children_of(cid).is_empty()
            || vtree.get(cid).is_some_and(|n| n.has_more_children);
        if enterable {
            navigate_target = Some(cid);
        } else {
            pane.selected_vid = Some(cid);
        }
    }
    if let Some(col_vid) = inter.collect_vid
        && let Some(node) = vtree.get(col_vid)
        && let Some(p) = &node.path_hint
    {
        action = Some(DiskViewAction::CollectPath {
            path: p.clone(),
            bytes: node.size,
        });
    }
    (navigate_target, action)
}

fn render_side_list(
    ui: &mut Ui,
    pane: &mut PaneState,
    vtree: &VirtualTree,
    focus_vid: VirtualNodeId,
    home: &str,
    theme: &Theme,
) -> (Option<VirtualNodeId>, Option<DiskViewAction>) {
    let mut nav_target = None;
    let mut action = None;

    let list_vid = pane
        .hovered_vid
        .filter(|&id| !vtree.children_of(id).is_empty())
        .unwrap_or(focus_vid);
    let Some(parent_node) = vtree.get(list_vid) else {
        return (None, None);
    };
    let total = parent_node.size.max(1);
    let q = pane.search_filter.trim().to_lowercase();

    egui::Frame::new()
        .fill(theme.surface)
        .stroke(Stroke::new(1.0_f32, theme.stroke))
        .corner_radius(cr(10.0))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&parent_node.label)
                        .size(13.0)
                        .strong()
                        .color(theme.text),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format_bytes(parent_node.size))
                            .size(12.5)
                            .strong()
                            .color(theme.accent),
                    );
                });
            });
            ui.add_space(4.0);

            let children: Vec<VirtualNodeId> = vtree
                .children_of(list_vid)
                .iter()
                .copied()
                .filter(|&cid| {
                    q.is_empty()
                        || vtree
                            .get(cid)
                            .is_some_and(|n| n.label.to_lowercase().contains(&q))
                })
                .collect();

            let row_h = 26.0;
            egui::ScrollArea::vertical()
                .id_salt(ui.scope_id().with("sunburst_sidelist"))
                .auto_shrink([false, false])
                .show_rows(ui, row_h, children.len(), |ui, range| {
                    for idx in range {
                        let cid = children[idx];
                        let node = &vtree.nodes[cid];
                        let frac = (node.size as f64 / total as f64).clamp(0.0, 1.0) as f32;
                        let is_selected = pane.selected_vid == Some(cid);
                        let key = address_key(&node.address);
                        let row_w = ui.available_width().max(120.0);
                        let sense = if node.path_hint.is_some() {
                            Sense::click_and_drag()
                        } else {
                            Sense::click()
                        };
                        let (rr, resp) =
                            ui.allocate_exact_size(Vec2::new(row_w, row_h - 2.0), sense);
                        if resp.drag_started()
                            && let Some(ref path) = node.path_hint
                        {
                            resp.dnd_set_drag_payload(LensDragPayload {
                                path: path.clone(),
                                collapsed_path: collapse_home(path, home),
                                label: node.label.clone(),
                                bytes: node.size,
                                source_dimension: None,
                            });
                        }
                        let hl =
                            resp.hovered() || is_selected || pane.hovered_sunburst_key == Some(key);
                        let h = ui.ctx().animate_bool_with_time(
                            ui.scope_id().with(("sl_row", cid)),
                            hl,
                            0.10,
                        );

                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            pane.hovered_sunburst_key = Some(key);
                        }

                        let p = ui.painter();
                        if h > 0.01 {
                            let bg = if is_selected {
                                with_alpha(theme.accent, 0.20)
                            } else {
                                with_alpha(theme.surface_hi, h)
                            };
                            p.rect_filled(rr, cr(6.0), bg);
                        }

                        let dot_col = pane
                            .sunburst_anim
                            .anims
                            .get(&key)
                            .map(|a| a.color)
                            .unwrap_or_else(|| theme.key_color(&node.color_key, 0));
                        let dot = Pos2::new(rr.left() + 12.0, rr.center().y);
                        match node.kind {
                            VirtualNodeKind::File { .. } => {
                                p.rect_filled(
                                    Rect::from_center_size(dot, Vec2::splat(8.0)),
                                    cr(2.0),
                                    dot_col,
                                );
                            }
                            _ => {
                                p.circle_filled(dot, 4.5, dot_col);
                            }
                        }

                        let sz_str = format!("{} ({:.0}%)", format_bytes(node.size), frac * 100.0);
                        let sz_font = FontId::proportional(11.5);
                        let sz_w = p
                            .layout_no_wrap(sz_str.clone(), sz_font.clone(), theme.text_dim)
                            .size()
                            .x;
                        let bar_w = 40.0;
                        let lbl_w = (rr.width() - 30.0 - sz_w - bar_w - 16.0).max(40.0);
                        let lbl_font = FontId::proportional(12.5);
                        let lbl = truncate_text(p, &node.label, &lbl_font, lbl_w);

                        p.text(
                            Pos2::new(rr.left() + 24.0, rr.center().y),
                            Align2::LEFT_CENTER,
                            lbl,
                            lbl_font,
                            theme.text,
                        );

                        let bar_rect = Rect::from_min_size(
                            Pos2::new(rr.right() - sz_w - bar_w - 14.0, rr.center().y - 2.0),
                            Vec2::new(bar_w, 4.0),
                        );
                        p.rect_filled(bar_rect, cr(2.0), theme.bg_bottom);
                        let fill_w = (bar_w * frac).max(if node.size > 0 { 2.0 } else { 0.0 });
                        p.rect_filled(
                            Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, 4.0)),
                            cr(2.0),
                            dot_col,
                        );

                        p.text(
                            Pos2::new(rr.right() - 8.0, rr.center().y),
                            Align2::RIGHT_CENTER,
                            sz_str,
                            sz_font,
                            lerp_color(theme.text_dim, theme.text, h),
                        );

                        if resp.double_clicked() {
                            if !node.children.is_empty() || node.has_more_children {
                                nav_target = Some(cid);
                            }
                        } else if resp.clicked() {
                            pane.selected_vid = Some(cid);
                        } else if resp.secondary_clicked()
                            && let Some(ref path) = node.path_hint
                        {
                            action = Some(DiskViewAction::CollectPath {
                                path: path.clone(),
                                bytes: node.size,
                            });
                        }
                    }
                });
        });

    (nav_target, action)
}

#[derive(Clone)]
struct OutlineRow {
    vid: VirtualNodeId,
    parent_vid: Option<VirtualNodeId>,
    depth: usize,
    expandable: bool,
    expanded: bool,
    parent_size: u64,
}

fn render_explorer_tree(
    ui: &mut Ui,
    pane: &mut PaneState,
    input: ExplorerSource<'_>,
    engine: &LensEngine,
    home: &str,
    theme: &Theme,
) -> Option<DiskViewAction> {
    let ExplorerSource {
        vtree,
        focus_vid,
        disk_tree,
    } = input;
    let mut action = None;
    let q = pane.search_filter.trim().to_lowercase();

    ui.horizontal(|ui| {
        ui.label(RichText::new(tr!(sort)).size(11.5).color(theme.text_dim));
        for (s, lbl) in [
            (ExplorerSort::SizeDesc, tr!(size)),
            (ExplorerSort::NameAsc, tr!(name)),
            (ExplorerSort::ItemsDesc, tr!(items)),
        ] {
            if ui.selectable_label(pane.explorer_sort == s, lbl).clicked() {
                pane.explorer_sort = s;
            }
        }
        ui.separator();
        if ui.small_button(tr!(expand_1)).clicked() {
            let mut to_expand = Vec::new();
            let mut to_materialize = Vec::new();
            for &cid in vtree.children_of(focus_vid) {
                let n = &vtree.nodes[cid];
                if !n.children.is_empty() || n.has_more_children {
                    to_expand.push(n.address.clone());
                    if n.has_more_children {
                        to_materialize.push(cid);
                    }
                }
            }
            for addr in to_expand {
                pane.expanded_addresses.insert(addr);
            }
            for cid in to_materialize {
                ensure_node_expanded_from_disk(pane, cid, disk_tree);
            }
        }
        if ui.small_button(tr!(collapse_all)).clicked() {
            pane.expanded_addresses.clear();
        }
    });

    let vtree = pane.virtual_tree.as_ref().unwrap().clone();

    fn sorted_children(
        vtree: &VirtualTree,
        vid: VirtualNodeId,
        sort: ExplorerSort,
    ) -> Vec<VirtualNodeId> {
        let mut kids = vtree.children_of(vid).to_vec();
        match sort {
            ExplorerSort::SizeDesc => {
                kids.sort_by_key(|&id| std::cmp::Reverse(vtree.nodes[id].size));
            }
            ExplorerSort::NameAsc => {
                kids.sort_by(|&a, &b| vtree.nodes[a].label.cmp(&vtree.nodes[b].label));
            }
            ExplorerSort::ItemsDesc => {
                kids.sort_by_key(|&id| std::cmp::Reverse(vtree.nodes[id].item_count));
            }
        }
        kids
    }

    struct OutlineFilter<'a> {
        pub sort: ExplorerSort,
        pub expanded: &'a std::collections::HashSet<String>,
        pub query: &'a str,
    }
    fn flatten_outline(
        vtree: &VirtualTree,
        vid: VirtualNodeId,
        parent_vid: Option<VirtualNodeId>,
        depth: usize,
        input: OutlineFilter<'_>,
        out: &mut Vec<OutlineRow>,
    ) {
        let OutlineFilter {
            sort,
            expanded,
            query,
        } = input;
        let parent_size = vtree.get(vid).map_or(1, |n| n.size).max(1);
        for cid in sorted_children(vtree, vid, sort) {
            let node = &vtree.nodes[cid];
            let expandable = !node.children.is_empty() || node.has_more_children;
            let is_open = expandable && expanded.contains(&node.address);
            let matches_self = query.is_empty() || node.label.to_lowercase().contains(query);
            if matches_self || is_open {
                out.push(OutlineRow {
                    vid: cid,
                    parent_vid,
                    depth,
                    expandable,
                    expanded: is_open,
                    parent_size,
                });
            }
            if is_open && out.len() < 4_000 {
                flatten_outline(
                    vtree,
                    cid,
                    Some(cid),
                    depth + 1,
                    OutlineFilter {
                        sort,
                        expanded,
                        query,
                    },
                    out,
                );
            }
        }
    }

    let mut rows = Vec::with_capacity(256);
    flatten_outline(
        &vtree,
        focus_vid,
        None,
        0,
        OutlineFilter {
            sort: pane.explorer_sort,
            expanded: &pane.expanded_addresses,
            query: &q,
        },
        &mut rows,
    );

    let mut toggle_expand: Option<(VirtualNodeId, String, bool)> = None;
    let mut zoom_target: Option<VirtualNodeId> = None;
    let mut scroll_to_selected = false;

    if !ui.ctx().egui_wants_keyboard_input() {
        let cur_row_idx = pane
            .selected_vid
            .and_then(|sid| rows.iter().position(|r| r.vid == sid))
            .unwrap_or(0);

        ui.input(|i| {
            if !rows.is_empty() && (i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::J)) {
                let next = (cur_row_idx + 1).min(rows.len() - 1);
                pane.selected_vid = Some(rows[next].vid);
                scroll_to_selected = true;
            } else if !rows.is_empty() && (i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::K)) {
                let prev = cur_row_idx.saturating_sub(1);
                pane.selected_vid = Some(rows[prev].vid);
                scroll_to_selected = true;
            } else if !rows.is_empty() && (i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::L))
            {
                let row = &rows[cur_row_idx];
                if row.expandable {
                    if !row.expanded {
                        toggle_expand = Some((row.vid, vtree.nodes[row.vid].address.clone(), true));
                    } else if cur_row_idx + 1 < rows.len()
                        && rows[cur_row_idx + 1].depth > row.depth
                    {
                        pane.selected_vid = Some(rows[cur_row_idx + 1].vid);
                        scroll_to_selected = true;
                    }
                }
            } else if !rows.is_empty() && (i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::H)) {
                let row = &rows[cur_row_idx];
                if row.expanded {
                    toggle_expand = Some((row.vid, vtree.nodes[row.vid].address.clone(), false));
                } else if let Some(pvid) = row.parent_vid {
                    pane.selected_vid = Some(pvid);
                    scroll_to_selected = true;
                } else if let Some(up) = vtree.get(focus_vid).and_then(|n| n.parent) {
                    zoom_target = Some(up);
                }
            } else if !rows.is_empty() && i.key_pressed(Key::Enter) {
                let row = &rows[cur_row_idx];
                if row.expandable {
                    zoom_target = Some(row.vid);
                }
            } else if i.key_pressed(Key::Backspace) || i.key_pressed(Key::Escape) {
                if let Some(up) = vtree.get(focus_vid).and_then(|n| n.parent) {
                    zoom_target = Some(up);
                }
            } else if !rows.is_empty() && i.key_pressed(Key::Space) {
                let node = &vtree.nodes[rows[cur_row_idx].vid];
                if let Some(ref p) = node.path_hint {
                    action = Some(DiskViewAction::CollectPath {
                        path: p.clone(),
                        bytes: node.size,
                    });
                }
            }
        });
    }

    let row_h = 24.0;
    let avail = ui.available_size();
    let list_h = (avail.y - 22.0).max(160.0);

    egui::Frame::new()
        .fill(theme.surface)
        .stroke(Stroke::new(1.0_f32, theme.stroke))
        .corner_radius(cr(10.0))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_min_height(list_h);
            egui::ScrollArea::vertical()
                .id_salt(ui.scope_id().with("recursive_explorer_rows"))
                .auto_shrink([false, false])
                .show_rows(ui, row_h, rows.len(), |ui, range| {
                    for idx in range {
                        let row = &rows[idx];
                        let node = &vtree.nodes[row.vid];
                        let is_selected = pane.selected_vid == Some(row.vid);
                        let frac =
                            (node.size as f64 / row.parent_size as f64).clamp(0.0, 1.0) as f32;

                        let row_w = ui.available_width().max(200.0);
                        let sense = if node.path_hint.is_some() {
                            Sense::click_and_drag()
                        } else {
                            Sense::click()
                        };
                        let (rr, resp) =
                            ui.allocate_exact_size(Vec2::new(row_w, row_h - 1.0), sense);
                        if resp.drag_started()
                            && let Some(ref path) = node.path_hint
                        {
                            resp.dnd_set_drag_payload(LensDragPayload {
                                path: path.clone(),
                                collapsed_path: collapse_home(path, home),
                                label: node.label.clone(),
                                bytes: node.size,
                                source_dimension: None,
                            });
                        }
                        let mut dnd_drop_hover = false;
                        if let VirtualNodeKind::DimensionBucket {
                            dimension,
                            mark: Some(mark_name),
                        } = &node.kind
                        {
                            dnd_drop_hover = resp.dnd_hover_payload::<LensDragPayload>().is_some();
                            if let Some(payload) = resp.dnd_release_payload::<LensDragPayload>() {
                                action = Some(DiskViewAction::AssignPathToMark {
                                    dimension: dimension.clone(),
                                    mark: mark_name.clone(),
                                    pattern: payload.pattern_for(DragPatternMode::ExactPath),
                                });
                            }
                        }

                        if is_selected && scroll_to_selected {
                            ui.scroll_to_rect(rr, None);
                        }

                        let hl = resp.hovered() || is_selected || dnd_drop_hover;
                        let h = ui.ctx().animate_bool_with_time(
                            ui.scope_id().with(("exp_row", row.vid)),
                            hl,
                            0.08,
                        );
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }

                        let p = ui.painter();
                        if h > 0.01 || dnd_drop_hover {
                            let bg = if dnd_drop_hover {
                                with_alpha(theme.accent, 0.30)
                            } else if is_selected {
                                with_alpha(theme.accent, 0.22)
                            } else {
                                with_alpha(theme.surface_hi, h)
                            };
                            p.rect_filled(rr, cr(5.0), bg);
                            if dnd_drop_hover {
                                p.rect_stroke(
                                    rr,
                                    cr(5.0),
                                    Stroke::new(1.5_f32, theme.accent),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        }

                        let indent_px = 16.0;
                        let base_x = rr.left() + 8.0 + row.depth as f32 * indent_px;

                        for g in 0..row.depth {
                            let gx = rr.left() + 14.0 + g as f32 * indent_px;
                            p.line_segment(
                                [Pos2::new(gx, rr.top()), Pos2::new(gx, rr.bottom())],
                                Stroke::new(1.0_f32, with_alpha(theme.stroke, 0.45)),
                            );
                        }

                        let chev_rect = Rect::from_center_size(
                            Pos2::new(base_x + 7.0, rr.center().y),
                            Vec2::new(16.0, row_h),
                        );
                        if row.expandable {
                            p.text(
                                chev_rect.center(),
                                Align2::CENTER_CENTER,
                                if row.expanded { "▾" } else { "▸" },
                                FontId::proportional(11.0),
                                theme.text_dim,
                            );
                        }

                        let icon_pos = Pos2::new(base_x + 21.0, rr.center().y);
                        let icon_col = theme.key_color(&node.color_key, row.depth);
                        match &node.kind {
                            VirtualNodeKind::DimensionBucket { .. } => {
                                p.text(
                                    icon_pos,
                                    Align2::CENTER_CENTER,
                                    "◆",
                                    FontId::proportional(10.5),
                                    theme.accent,
                                );
                            }
                            VirtualNodeKind::File { .. } => {
                                p.rect_filled(
                                    Rect::from_center_size(icon_pos, Vec2::splat(7.5)),
                                    cr(2.0),
                                    icon_col,
                                );
                            }
                            _ => {
                                p.circle_filled(icon_pos, 4.2, icon_col);
                            }
                        }

                        let mut right_cursor = rr.right() - 8.0;
                        let collect_rect = Rect::from_center_size(
                            Pos2::new(right_cursor - 10.0, rr.center().y),
                            Vec2::new(20.0, 18.0),
                        );
                        let can_collect = node.path_hint.as_ref().is_some_and(|path| {
                            !evaluate_path_safety(path, Some(home)).is_protected()
                        });
                        if can_collect && hl {
                            p.rect_filled(collect_rect, cr(4.0), with_alpha(theme.accent, 0.22));
                            p.text(
                                collect_rect.center(),
                                Align2::CENTER_CENTER,
                                "+",
                                FontId::proportional(12.0),
                                theme.accent,
                            );
                        }
                        if can_collect {
                            right_cursor -= 26.0;
                        }

                        let sz_str = format!("{}  {:>3.0}%", format_bytes(node.size), frac * 100.0);
                        let sz_font = FontId::proportional(11.5);
                        let sz_w = p
                            .layout_no_wrap(sz_str.clone(), sz_font.clone(), theme.text)
                            .size()
                            .x;
                        p.text(
                            Pos2::new(right_cursor, rr.center().y),
                            Align2::RIGHT_CENTER,
                            sz_str,
                            sz_font,
                            lerp_color(theme.text_dim, theme.text, h),
                        );
                        right_cursor -= sz_w + 12.0;

                        let bar_w = 64.0;
                        if right_cursor - (base_x + 34.0) > bar_w + 90.0 {
                            let bar_rect = Rect::from_min_size(
                                Pos2::new(right_cursor - bar_w, rr.center().y - 2.5),
                                Vec2::new(bar_w, 5.0),
                            );
                            p.rect_filled(bar_rect, cr(2.5), theme.bg_bottom);
                            let fill_w = (bar_w * frac).max(if node.size > 0 { 2.0 } else { 0.0 });
                            rounded_hgradient(
                                p,
                                Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, 5.0)),
                                2.5,
                                icon_col,
                                theme.accent,
                            );
                            right_cursor -= bar_w + 12.0;
                        }

                        if let Some(ref path) = node.path_hint
                            && right_cursor - (base_x + 34.0) > 160.0
                        {
                            let marks = engine.classify_path(path);
                            if let Some(m) = marks.get("Care").or_else(|| marks.get("Tool")) {
                                let mf = FontId::proportional(10.0);
                                let mw =
                                    p.layout_no_wrap(m.clone(), mf.clone(), theme.text).size().x
                                        + 10.0;
                                if right_cursor - (base_x + 34.0) > mw + 90.0 {
                                    let mr = Rect::from_min_size(
                                        Pos2::new(right_cursor - mw, rr.center().y - 8.0),
                                        Vec2::new(mw, 16.0),
                                    );
                                    p.rect_filled(
                                        mr,
                                        cr(8.0),
                                        with_alpha(theme.key_color(m, 0), 0.24),
                                    );
                                    p.text(
                                        mr.center(),
                                        Align2::CENTER_CENTER,
                                        m,
                                        mf,
                                        theme.text_dim,
                                    );
                                    right_cursor -= mw + 8.0;
                                }
                            }
                        }

                        let label_x = base_x + 31.0;
                        let max_lbl_w = (right_cursor - label_x).max(30.0);
                        let lbl_font = FontId::proportional(12.5);
                        let lbl = truncate_text(p, &node.label, &lbl_font, max_lbl_w);
                        p.text(
                            Pos2::new(label_x, rr.center().y),
                            Align2::LEFT_CENTER,
                            lbl,
                            lbl_font,
                            theme.text,
                        );

                        if resp.clicked() {
                            let click_pos = resp.interact_pointer_pos();
                            if can_collect
                                && hl
                                && click_pos.is_some_and(|cp| collect_rect.contains(cp))
                            {
                                if let Some(ref path) = node.path_hint {
                                    action = Some(DiskViewAction::CollectPath {
                                        path: path.clone(),
                                        bytes: node.size,
                                    });
                                }
                            } else if row.expandable
                                && click_pos.is_some_and(|cp| chev_rect.contains(cp))
                            {
                                toggle_expand =
                                    Some((row.vid, node.address.clone(), !row.expanded));
                            } else {
                                pane.selected_vid = Some(row.vid);
                            }
                        }
                        if resp.double_clicked() && row.expandable {
                            zoom_target = Some(row.vid);
                        }
                        if resp.secondary_clicked()
                            && can_collect
                            && let Some(ref path) = node.path_hint
                        {
                            action = Some(DiskViewAction::CollectPath {
                                path: path.clone(),
                                bytes: node.size,
                            });
                        }
                    }
                });
        });

    if let Some((vid, addr, open)) = toggle_expand {
        if open {
            pane.expanded_addresses.insert(addr);
            ensure_node_expanded_from_disk(pane, vid, disk_tree);
        } else {
            pane.expanded_addresses.remove(&addr);
        }
    }
    if let Some(target) = zoom_target {
        ensure_node_expanded_from_disk(pane, target, disk_tree);
        pane.navigate_to(target);
    }

    action
}

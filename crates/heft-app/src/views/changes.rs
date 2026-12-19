use heft_core::HostId;
use heft_ui::tr;
pub struct ChangePanel {
    pub compact_split: bool,
    pub is_secondary: bool,
}
pub struct HostSelection<'a> {
    pub hosts: &'a HashMap<HostId, HostRuntimeState>,
    pub hosts_order: &'a [HostId],
    pub active_host_id: &'a HostId,
}
use crate::state::{
    ChangeModeState, ChangeViewMode, ExplorerSort, HostRuntimeState, RouteMode, rebuild_diff_vtree,
};
use chrono::{Local, TimeZone};
use egui::{self, Key, RichText, Stroke, Ui, Vec2};
use heft_core::format::{format_bytes, format_bytes_signed};
use heft_core::safety::evaluate_path_safety;
use heft_core::snapshot::{
    ChangeMetric, ChangeResource, DiffEntry, DiffStatus, SnapshotDiff, SnapshotMeta, SnapshotScope,
};
use heft_core::tree::{VirtualNode, VirtualNodeId, VirtualTree};
use heft_lenses::{LensEngine, LensRoute, ResourceKind};
use heft_ui::{
    IconKind, PillStyle, Theme, badge, card, cr, icon_button, icon_pill_button, paint_sunburst,
    paint_treemap, pill_button, with_alpha,
};
use std::collections::HashMap;

pub enum ChangesAction {
    None,
    RefreshList,
    OpenSaveModal(SnapshotScope),
    SelectBaseline(Option<String>),
    SelectTarget(Option<String>),
    SwapSnapshots,
    LoadIntoDisk(String),
    TogglePin(String),
    DeleteSnapshot(String),
    RenameSnapshot { id: String, label: String },
    CollectPath { path: String, bytes: u64 },
    JumpToLensStudio,
}

pub fn render_changes_view(
    ui: &mut Ui,
    change: &mut ChangeModeState,
    input: HostSelection<'_>,
    locked_resource: ChangeResource,
    engine: &LensEngine,
    theme: &Theme,
) -> ChangesAction {
    let HostSelection {
        hosts,
        hosts_order,
        active_host_id,
    } = input;
    let mut action = ChangesAction::None;

    if change.resource != locked_resource {
        change.resource = locked_resource;
        if matches!(
            locked_resource,
            ChangeResource::Cpu | ChangeResource::Memory
        ) && change.view_mode == ChangeViewMode::DeltaList
        {
            change.view_mode = ChangeViewMode::Processes;
        }
        rebuild_diff_vtree(change, engine);
    }

    let save_scope = match locked_resource {
        ChangeResource::Disk => SnapshotScope::disk_only(),
        ChangeResource::Cpu => SnapshotScope::from_parts(false, true, false),
        ChangeResource::Memory => SnapshotScope::from_parts(false, false, true),
    };
    let snap_matches_resource = |m: &SnapshotMeta| match locked_resource {
        ChangeResource::Disk => m.includes_disk(),
        ChangeResource::Cpu => m.includes_cpu(),
        ChangeResource::Memory => m.includes_memory(),
    };
    let has_matching_snaps = change.snapshots.iter().any(snap_matches_resource);

    card(ui, theme, |ui| {
        let matching_snaps: Vec<&SnapshotMeta> = change
            .snapshots
            .iter()
            .filter(|m| snap_matches_resource(m))
            .collect();
        let other_snaps: Vec<&SnapshotMeta> = change
            .snapshots
            .iter()
            .filter(|m| !snap_matches_resource(m))
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(tr!(baseline_a))
                    .size(12.0)
                    .color(theme.text_dim),
            );
            let base_label = change
                .baseline_id
                .as_deref()
                .and_then(|id| change.snapshots.iter().find(|s| s.id == id))
                .map(format_meta_short)
                .unwrap_or_else(|| tr!(select_baseline_snapshot).to_string());

            egui::ComboBox::from_id_salt("changes_baseline_combo")
                .selected_text(base_label)
                .width(235.0)
                .show_ui(ui, |ui| {
                    for meta in &matching_snaps {
                        let selected = change.baseline_id.as_deref() == Some(meta.id.as_str());
                        if ui
                            .selectable_label(selected, format_meta_short(meta))
                            .clicked()
                        {
                            action = ChangesAction::SelectBaseline(Some(meta.id.clone()));
                        }
                    }
                    if !other_snaps.is_empty() {
                        ui.separator();
                        ui.label(
                            RichText::new(tr!(other_resource_snapshots))
                                .size(10.5)
                                .color(theme.text_faint),
                        );
                        for meta in &other_snaps {
                            let selected = change.baseline_id.as_deref() == Some(meta.id.as_str());
                            if ui
                                .selectable_label(selected, format_meta_short(meta))
                                .clicked()
                            {
                                action = ChangesAction::SelectBaseline(Some(meta.id.clone()));
                            }
                        }
                    }
                });

            if icon_button(
                ui,
                ui.scope_id().with("chg_swap_btn"),
                IconKind::Swap,
                26.0,
                false,
                tr!(swap_baseline_and_target),
                theme,
            )
            .clicked()
            {
                action = ChangesAction::SwapSnapshots;
            }

            ui.label(
                RichText::new(tr!(target_b))
                    .size(12.0)
                    .color(theme.text_dim),
            );
            let active_host_label = hosts
                .get(&change.live_host_id)
                .map(|h| h.profile.label.clone())
                .unwrap_or_else(|| active_host_id.to_string());
            let target_label = match change.target_id.as_deref() {
                None => format!(tr!(live_fmt_2), active_host_label = active_host_label),
                Some(id) => change
                    .snapshots
                    .iter()
                    .find(|s| s.id == id)
                    .map(format_meta_short)
                    .unwrap_or_else(|| id.to_string()),
            };

            egui::ComboBox::from_id_salt("changes_target_combo")
                .selected_text(target_label)
                .width(235.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            change.target_id.is_none(),
                            format!(tr!(live_fmt_2), active_host_label = active_host_label),
                        )
                        .clicked()
                    {
                        action = ChangesAction::SelectTarget(None);
                    }
                    if hosts_order.len() > 1 {
                        ui.separator();
                        for hid in hosts_order {
                            if let Some(h) = hosts.get(hid) {
                                let is_sel =
                                    change.target_id.is_none() && change.live_host_id == *hid;
                                if ui
                                    .selectable_label(
                                        is_sel,
                                        format!(tr!(live_fmt_3), h.profile.label),
                                    )
                                    .clicked()
                                {
                                    change.live_host_id = hid.clone();
                                    change.last_diff_pair = None;
                                    action = ChangesAction::SelectTarget(None);
                                }
                            }
                        }
                    }
                    if !matching_snaps.is_empty() {
                        ui.separator();
                        for meta in &matching_snaps {
                            let selected = change.target_id.as_deref() == Some(meta.id.as_str());
                            if ui
                                .selectable_label(selected, format_meta_short(meta))
                                .clicked()
                            {
                                action = ChangesAction::SelectTarget(Some(meta.id.clone()));
                            }
                        }
                    }
                    if !other_snaps.is_empty() {
                        ui.separator();
                        for meta in &other_snaps {
                            let selected = change.target_id.as_deref() == Some(meta.id.as_str());
                            if ui
                                .selectable_label(selected, format_meta_short(meta))
                                .clicked()
                            {
                                action = ChangesAction::SelectTarget(Some(meta.id.clone()));
                            }
                        }
                    }
                });

            ui.separator();

            let can_save = hosts
                .get(active_host_id)
                .is_some_and(|h| h.scan.live_disk().is_some() || !h.telemetry_history.is_empty());

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if pill_button(
                    ui,
                    ui.scope_id().with("chg_mgr_toggle"),
                    &format!(tr!(manage_fmt), change.snapshots.len()),
                    change.show_manager,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                {
                    change.show_manager = !change.show_manager;
                    if change.show_manager {
                        action = ChangesAction::RefreshList;
                    }
                }

                ui.add_enabled_ui(can_save && !change.is_saving_snapshot, |ui| {
                    if icon_pill_button(
                        ui,
                        ui.scope_id().with("chg_save_snap_btn"),
                        IconKind::Snapshot,
                        if change.is_saving_snapshot {
                            tr!(saving)
                        } else {
                            tr!(save_snapshot)
                        },
                        false,
                        PillStyle::Primary,
                        theme,
                    )
                    .clicked()
                    {
                        action = ChangesAction::OpenSaveModal(save_scope);
                    }
                });
            });
        });
    });

    if change.show_manager
        && let Some(mgr_act) = render_snapshot_manager(ui, change, theme)
    {
        return mgr_act;
    }

    ui.add_space(6.0);

    if !has_matching_snaps {
        card(ui, theme, |ui| {
            ui.label(
                RichText::new(format!(
                    tr!(no_snapshots_saved_yet_fmt),
                    locked_resource.label()
                ))
                .size(16.0)
                .strong()
                .color(theme.text),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    tr!(capture_a_snapshot_save_snapshot_above_or_cmd_fmt),
                    locked_resource.label()
                ))
                .size(12.5)
                .color(theme.text_dim),
            );
        });
        return action;
    }

    if change.is_computing_diff {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new(format!(tr!(computing_deltas_fmt), locked_resource.label()))
                    .size(12.5)
                    .color(theme.accent),
            );
        });
    }

    let Some(diff) = change.diff.clone() else {
        card(ui, theme, |ui| {
            ui.label(
                RichText::new(tr!(select_a_baseline_snapshot_a_and_a_target))
                    .size(13.0)
                    .color(theme.text_dim),
            );
        });
        return action;
    };

    let res_available = match locked_resource {
        ChangeResource::Disk => diff.has_disk_diff,
        ChangeResource::Cpu => diff.has_cpu_diff || !diff.process_diffs.is_empty(),
        ChangeResource::Memory => diff.has_memory_diff || !diff.process_diffs.is_empty(),
    };
    if !res_available {
        card(ui, theme, |ui| {
            ui.label(
                RichText::new(format!(
                    tr!(selected_baseline_target_pair_does_not_include_data_fmt),
                    locked_resource.label(),
                    locked_resource.label()
                ))
                .size(12.5)
                .color(theme.text_dim),
            );
        });
        return action;
    }

    render_diff_kpis(ui, &diff, change.resource, theme);
    ui.add_space(6.0);

    let mut rebuild_needed = false;
    card(ui, theme, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr!(metric)).size(11.5).color(theme.text_dim));
            for metric in ChangeMetric::ALL {
                let active = change.metric == metric;
                if pill_button(
                    ui,
                    ui.scope_id().with(("chg_metric", metric.label())),
                    metric.label(),
                    active,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                    && !active
                {
                    change.metric = metric;
                    rebuild_needed = true;
                }
            }

            ui.separator();
            ui.label(RichText::new(tr!(route)).size(11.5).color(theme.text_dim));
            let is_path = matches!(change.route_mode, RouteMode::Path);
            if pill_button(
                ui,
                ui.scope_id().with("chg_route_path"),
                if change.resource == ChangeResource::Disk {
                    tr!(path)
                } else {
                    tr!(by_process)
                },
                is_path,
                PillStyle::Subtle,
                theme,
            )
            .clicked()
                && !is_path
            {
                change.route_mode = RouteMode::Path;
                rebuild_needed = true;
            }
            let target_rk = match change.resource {
                ChangeResource::Disk => ResourceKind::Disk,
                ChangeResource::Cpu => ResourceKind::Cpu,
                ChangeResource::Memory => ResourceKind::Memory,
            };
            for view in engine
                .config()
                .views
                .iter()
                .filter(|v| v.resource == target_rk)
                .take(4)
            {
                let active = matches!(
                    &change.route_mode,
                    RouteMode::Lens(r) if r.arrange == view.route.arrange && r.filters == view.route.filters
                );
                if pill_button(
                    ui,
                    ui.scope_id().with(("chg_route_view", &view.name)),
                    &view.name,
                    active,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                {
                    change.route_mode = RouteMode::Lens(LensRoute {
                        arrange: view.route.arrange.clone(),
                        filters: view.route.filters.clone(),
                    });
                    rebuild_needed = true;
                }
            }
            if pill_button(
                ui,
                ui.scope_id().with("chg_edit_lenses"),
                tr!(lenses_2),
                false,
                PillStyle::Subtle,
                theme,
            )
            .clicked()
            {
                action = ChangesAction::JumpToLensStudio;
            }

            ui.separator();
            for (mode, label) in [
                (ChangeViewMode::Sunburst, tr!(sunburst)),
                (ChangeViewMode::Treemap, tr!(treemap)),
                (ChangeViewMode::Explorer, tr!(explorer)),
                (ChangeViewMode::DeltaList, tr!(delta_table)),
                (ChangeViewMode::Processes, tr!(processes)),
            ] {
                if mode == ChangeViewMode::DeltaList && change.resource != ChangeResource::Disk {
                    continue;
                }
                let active = change.view_mode == mode;
                if pill_button(
                    ui,
                    ui.scope_id().with(("chg_view_mode", label)),
                    label,
                    active,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                {
                    change.view_mode = mode;
                }
            }

            ui.separator();
            if icon_pill_button(
                ui,
                ui.scope_id().with("chg_inpage_split"),
                IconKind::Split,
                tr!(split),
                change.split_enabled,
                PillStyle::Subtle,
                theme,
            )
            .on_hover_text(tr!(compare_two_diff_visualizations_side_by_side_cmd))
            .clicked()
            {
                change.toggle_split();
            }
            if change.split_enabled {
                ui.label(RichText::new(tr!(vs)).size(11.0).color(theme.text_faint));
                for (mode, label) in [
                    (ChangeViewMode::Sunburst, tr!(sunburst)),
                    (ChangeViewMode::Treemap, tr!(treemap)),
                    (ChangeViewMode::Explorer, tr!(explorer)),
                    (ChangeViewMode::DeltaList, tr!(delta)),
                    (ChangeViewMode::Processes, tr!(procs)),
                ] {
                    if mode == ChangeViewMode::DeltaList && change.resource != ChangeResource::Disk
                    {
                        continue;
                    }
                    if pill_button(
                        ui,
                        ui.scope_id().with(("chg_split_sec", label)),
                        label,
                        change.split_secondary == mode,
                        PillStyle::Ghost,
                        theme,
                    )
                    .clicked()
                    {
                        change.split_secondary = mode;
                    }
                }
            }
        });
    });

    if rebuild_needed {
        rebuild_diff_vtree(change, engine);
    }

    if !ui.ctx().egui_wants_keyboard_input() {
        if ui.input(|i| i.key_pressed(Key::V)) {
            change.view_mode = match change.view_mode {
                ChangeViewMode::Sunburst => ChangeViewMode::Treemap,
                ChangeViewMode::Treemap => ChangeViewMode::Explorer,
                ChangeViewMode::Explorer => {
                    if change.resource == ChangeResource::Disk {
                        ChangeViewMode::DeltaList
                    } else {
                        ChangeViewMode::Processes
                    }
                }
                ChangeViewMode::DeltaList => ChangeViewMode::Processes,
                ChangeViewMode::Processes => ChangeViewMode::Sunburst,
            };
        }
        if ui.input(|i| i.key_pressed(Key::M)) {
            change.metric = match change.metric {
                ChangeMetric::Growth => ChangeMetric::Shrink,
                ChangeMetric::Shrink => ChangeMetric::AbsChange,
                ChangeMetric::AbsChange => ChangeMetric::Growth,
            };
            rebuild_diff_vtree(change, engine);
        }
        if ui.input(|i| i.key_pressed(Key::Slash)) {
            change.focus_search_requested = true;
        }
    }

    if change.split_enabled {
        let primary_mode = change.view_mode;
        let secondary_mode = change.split_secondary;
        let avail_w = ui.available_width().max(320.0);
        let half_w = ((avail_w - 10.0) * 0.5).max(180.0);
        let content_h = ui.available_height().max(300.0);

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
                            ui.push_id("chg_split_left", |ui| {
                                if let Some(act) = render_change_viz_panel(
                                    ui,
                                    primary_mode,
                                    &diff,
                                    change,
                                    engine,
                                    ChangePanel {
                                        compact_split: true,
                                        is_secondary: false,
                                    },
                                    theme,
                                ) {
                                    action = act;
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
                            ui.push_id("chg_split_right", |ui| {
                                if let Some(act) = render_change_viz_panel(
                                    ui,
                                    secondary_mode,
                                    &diff,
                                    change,
                                    engine,
                                    ChangePanel {
                                        compact_split: true,
                                        is_secondary: true,
                                    },
                                    theme,
                                ) {
                                    action = act;
                                }
                            });
                        });
                },
            );
        });
    } else {
        let mode = change.view_mode;
        if let Some(act) = render_change_viz_panel(
            ui,
            mode,
            &diff,
            change,
            engine,
            ChangePanel {
                compact_split: false,
                is_secondary: false,
            },
            theme,
        ) {
            action = act;
        }
    }

    action
}

fn render_change_viz_panel(
    ui: &mut Ui,
    mode: ChangeViewMode,
    diff: &SnapshotDiff,
    change: &mut ChangeModeState,
    engine: &LensEngine,
    input: ChangePanel,
    theme: &Theme,
) -> Option<ChangesAction> {
    let ChangePanel {
        compact_split,
        is_secondary,
    } = input;
    match mode {
        ChangeViewMode::Processes => {
            render_process_changes(ui, diff, &mut change.search_filter, theme);
            None
        }
        ChangeViewMode::DeltaList => render_delta_table(ui, diff, change, engine, theme),
        ChangeViewMode::Sunburst | ChangeViewMode::Treemap | ChangeViewMode::Explorer => {
            render_diff_tree_views(
                ui,
                mode,
                diff,
                change,
                engine,
                ChangePanel {
                    compact_split,
                    is_secondary,
                },
                theme,
            )
        }
    }
}

fn render_snapshot_manager(
    ui: &mut Ui,
    change: &mut ChangeModeState,
    theme: &Theme,
) -> Option<ChangesAction> {
    let mut action = None;
    card(ui, theme, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr!(saved_snapshots))
                    .size(13.5)
                    .strong()
                    .color(theme.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if pill_button(
                    ui,
                    ui.scope_id().with("mgr_refresh_btn"),
                    tr!(refresh),
                    false,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                {
                    action = Some(ChangesAction::RefreshList);
                }
            });
        });
        ui.separator();

        if change.snapshots.is_empty() {
            ui.label(
                RichText::new(tr!(no_snapshots_found))
                    .size(12.0)
                    .color(theme.text_dim),
            );
            return;
        }

        egui::ScrollArea::vertical()
            .id_salt("snapshot_mgr_scroll")
            .max_height(200.0)
            .show(ui, |ui| {
                for meta in &change.snapshots {
                    let is_a = change.baseline_id.as_deref() == Some(meta.id.as_str());
                    let is_b = change.target_id.as_deref() == Some(meta.id.as_str());
                    ui.horizontal(|ui| {
                        if icon_button(
                            ui,
                            ui.scope_id().with(("mgr_pin", &meta.id)),
                            IconKind::Pin,
                            24.0,
                            meta.pinned,
                            if meta.pinned {
                                tr!(unpin_snapshot)
                            } else {
                                tr!(pin_snapshot)
                            },
                            theme,
                        )
                        .clicked()
                        {
                            action = Some(ChangesAction::TogglePin(meta.id.clone()));
                        }

                        if change.rename_target_id.as_deref() == Some(meta.id.as_str()) {
                            let ed = egui::TextEdit::singleline(&mut change.rename_input)
                                .desired_width(160.0);
                            let resp = ui.add(ed);
                            let enter =
                                resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                            if pill_button(
                                ui,
                                ui.scope_id().with(("mgr_save_rn", &meta.id)),
                                tr!(save),
                                true,
                                PillStyle::Primary,
                                theme,
                            )
                            .clicked()
                                || enter
                            {
                                action = Some(ChangesAction::RenameSnapshot {
                                    id: meta.id.clone(),
                                    label: change.rename_input.clone(),
                                });
                                change.rename_target_id = None;
                            }
                        } else {
                            ui.label(
                                RichText::new(&meta.label)
                                    .size(12.5)
                                    .strong()
                                    .color(theme.text),
                            );
                        }

                        for b in meta.scope_badges() {
                            badge(ui, b, with_alpha(theme.accent, 0.16), theme.accent);
                        }

                        ui.label(
                            RichText::new(format!(
                                "{} · {}",
                                format_meta_metrics(meta),
                                format_timestamp(meta.created_at_ms)
                            ))
                            .size(11.0)
                            .color(theme.text_dim),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if !meta.pinned
                                && pill_button(
                                    ui,
                                    ui.scope_id().with(("mgr_del", &meta.id)),
                                    tr!(delete),
                                    false,
                                    PillStyle::Danger,
                                    theme,
                                )
                                .clicked()
                            {
                                action = Some(ChangesAction::DeleteSnapshot(meta.id.clone()));
                            }
                            if pill_button(
                                ui,
                                ui.scope_id().with(("mgr_rn", &meta.id)),
                                tr!(rename),
                                false,
                                PillStyle::Subtle,
                                theme,
                            )
                            .clicked()
                            {
                                change.rename_target_id = Some(meta.id.clone());
                                change.rename_input = meta.label.clone();
                            }
                            if meta.includes_disk()
                                && pill_button(
                                    ui,
                                    ui.scope_id().with(("mgr_open", &meta.id)),
                                    tr!(open_in_disk),
                                    false,
                                    PillStyle::Subtle,
                                    theme,
                                )
                                .clicked()
                            {
                                action = Some(ChangesAction::LoadIntoDisk(meta.id.clone()));
                            }
                            if pill_button(
                                ui,
                                ui.scope_id().with(("mgr_set_b", &meta.id)),
                                tr!(set_b),
                                is_b,
                                PillStyle::Subtle,
                                theme,
                            )
                            .clicked()
                            {
                                action = Some(ChangesAction::SelectTarget(Some(meta.id.clone())));
                            }
                            if pill_button(
                                ui,
                                ui.scope_id().with(("mgr_set_a", &meta.id)),
                                tr!(set_a),
                                is_a,
                                PillStyle::Subtle,
                                theme,
                            )
                            .clicked()
                            {
                                action = Some(ChangesAction::SelectBaseline(Some(meta.id.clone())));
                            }
                        });
                    });
                }
            });
    });
    action
}

fn render_diff_kpis(ui: &mut Ui, diff: &SnapshotDiff, resource: ChangeResource, theme: &Theme) {
    ui.columns(4, |cols| match resource {
        ChangeResource::Disk => {
            card(&mut cols[0], theme, |ui| {
                ui.label(
                    RichText::new(tr!(net_disk))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                let net_color = delta_color(diff.net_bytes, theme);
                ui.label(
                    RichText::new(format_bytes_signed(diff.net_bytes))
                        .size(18.0)
                        .strong()
                        .color(net_color),
                );
                ui.label(
                    RichText::new(format!(
                        "{} → {}",
                        format_bytes(diff.before_total_bytes),
                        format_bytes(diff.after_total_bytes)
                    ))
                    .size(11.0)
                    .color(theme.text_dim),
                );
            });
            card(&mut cols[1], theme, |ui| {
                ui.label(
                    RichText::new(tr!(added_grew))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                ui.label(
                    RichText::new(format!("+{}", format_bytes(diff.growth_bytes)))
                        .size(18.0)
                        .strong()
                        .color(theme.danger),
                );
                let c = diff.entries.iter().filter(|e| e.delta_bytes > 0).count();
                ui.label(
                    RichText::new(format!(tr!(changed_paths_fmt), c = c))
                        .size(11.0)
                        .color(theme.text_dim),
                );
            });
            card(&mut cols[2], theme, |ui| {
                ui.label(
                    RichText::new(tr!(removed_freed))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                ui.label(
                    RichText::new(format!("-{}", format_bytes(diff.shrink_bytes)))
                        .size(18.0)
                        .strong()
                        .color(theme.ok),
                );
                let c = diff.entries.iter().filter(|e| e.delta_bytes < 0).count();
                ui.label(
                    RichText::new(format!(tr!(changed_paths_fmt), c = c))
                        .size(11.0)
                        .color(theme.text_dim),
                );
            });
            card(&mut cols[3], theme, |ui| {
                ui.label(
                    RichText::new(tr!(cpu_ram))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                match (diff.before_mem_bytes, diff.after_mem_bytes) {
                    (Some(bm), Some(am)) => {
                        let dm = am as i64 - bm as i64;
                        let col = if dm > 0 { theme.warn } else { theme.ok };
                        ui.label(
                            RichText::new(format!(tr!(ram_fmt), format_bytes_signed(dm)))
                                .size(16.0)
                                .strong()
                                .color(col),
                        );
                    }
                    _ => {
                        ui.label(
                            RichText::new(tr!(no_ram_telemetry))
                                .size(14.0)
                                .color(theme.text_dim),
                        );
                    }
                }
                match (diff.before_cpu_pct, diff.after_cpu_pct) {
                    (Some(bc), Some(ac)) => {
                        ui.label(
                            RichText::new(format!(tr!(cpu_fmt), ac - bc, ac = ac, bc = bc))
                                .size(11.0)
                                .color(theme.text_dim),
                        );
                    }
                    _ => {
                        ui.label(
                            RichText::new(format!(
                                tr!(process_shifts_fmt),
                                diff.process_diffs.len()
                            ))
                            .size(11.0)
                            .color(theme.text_dim),
                        );
                    }
                }
            });
        }
        ChangeResource::Cpu => {
            let (bc, ac) = (
                diff.before_cpu_pct.unwrap_or(0.0),
                diff.after_cpu_pct.unwrap_or(0.0),
            );
            let dc = ac - bc;
            card(&mut cols[0], theme, |ui| {
                ui.label(
                    RichText::new(tr!(net_cpu))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                ui.label(
                    RichText::new(format!("{dc:+.1}%"))
                        .size(18.0)
                        .strong()
                        .color(if dc > 0.0 { theme.danger } else { theme.ok }),
                );
                ui.label(
                    RichText::new(format!("{bc:.1}% → {ac:.1}%"))
                        .size(11.0)
                        .color(theme.text_dim),
                );
            });
            card(&mut cols[1], theme, |ui| {
                ui.label(
                    RichText::new(tr!(load_avg_1m_5m))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                match (diff.before_load_avg, diff.after_load_avg) {
                    (Some(bl), Some(al)) => {
                        let d1 = al[0] - bl[0];
                        ui.label(
                            RichText::new(format!("{d1:+.2}"))
                                .size(18.0)
                                .strong()
                                .color(if d1 > 0.0 { theme.warn } else { theme.ok }),
                        );
                        ui.label(
                            RichText::new(format!(tr!(msg_1m_fmt), bl[0], al[0]))
                                .size(11.0)
                                .color(theme.text_dim),
                        );
                    }
                    _ => {
                        ui.label(RichText::new("—").size(16.0).color(theme.text_dim));
                    }
                }
            });
            card(&mut cols[2], theme, |ui| {
                ui.label(
                    RichText::new(tr!(top_cpu_mover))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                if let Some(top) = diff.process_diffs.iter().max_by(|a, b| {
                    a.delta_cpu_pct
                        .abs()
                        .partial_cmp(&b.delta_cpu_pct.abs())
                        .unwrap()
                }) {
                    ui.label(
                        RichText::new(format!("{}: {:+.1}%", top.key, top.delta_cpu_pct))
                            .size(15.0)
                            .strong()
                            .color(if top.delta_cpu_pct > 0.0 {
                                theme.warn
                            } else {
                                theme.ok
                            }),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{:.1}% → {:.1}%",
                            top.before_cpu_pct, top.after_cpu_pct
                        ))
                        .size(11.0)
                        .color(theme.text_dim),
                    );
                } else {
                    ui.label(
                        RichText::new(tr!(no_process_delta))
                            .size(13.0)
                            .color(theme.text_dim),
                    );
                }
            });
            card(&mut cols[3], theme, |ui| {
                ui.label(
                    RichText::new(tr!(per_core_cpu))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                let n = diff
                    .before_per_core_pct
                    .len()
                    .min(diff.after_per_core_pct.len());
                if n == 0 {
                    ui.label(
                        RichText::new(tr!(unavailable))
                            .size(13.0)
                            .color(theme.text_dim),
                    );
                } else {
                    let max_rise = (0..n)
                        .map(|i| diff.after_per_core_pct[i] - diff.before_per_core_pct[i])
                        .fold(0.0_f32, |acc, v| if v.abs() > acc.abs() { v } else { acc });
                    ui.label(
                        RichText::new(format!(tr!(cores_peak_fmt), max_rise = max_rise, n = n))
                            .size(14.0)
                            .strong()
                            .color(theme.accent),
                    );
                    ui.label(
                        RichText::new(format!(tr!(process_shifts_fmt), diff.process_diffs.len()))
                            .size(11.0)
                            .color(theme.text_dim),
                    );
                }
            });
        }
        ChangeResource::Memory => {
            let bm = diff.before_mem_bytes.unwrap_or(0);
            let am = diff.after_mem_bytes.unwrap_or(0);
            let dm = am as i64 - bm as i64;
            card(&mut cols[0], theme, |ui| {
                ui.label(
                    RichText::new(tr!(net_ram))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                ui.label(
                    RichText::new(format_bytes_signed(dm))
                        .size(18.0)
                        .strong()
                        .color(delta_color(dm, theme)),
                );
                ui.label(
                    RichText::new(format!("{} → {}", format_bytes(bm), format_bytes(am)))
                        .size(11.0)
                        .color(theme.text_dim),
                );
            });
            card(&mut cols[1], theme, |ui| {
                ui.label(
                    RichText::new(tr!(swap_used))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                let bs = diff.before_swap_bytes.unwrap_or(0);
                let asw = diff.after_swap_bytes.unwrap_or(0);
                let ds = asw as i64 - bs as i64;
                ui.label(
                    RichText::new(format_bytes_signed(ds))
                        .size(18.0)
                        .strong()
                        .color(delta_color(ds, theme)),
                );
                ui.label(
                    RichText::new(format!("{} → {}", format_bytes(bs), format_bytes(asw)))
                        .size(11.0)
                        .color(theme.text_dim),
                );
            });
            card(&mut cols[2], theme, |ui| {
                ui.label(
                    RichText::new(tr!(top_ram_grower))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                if let Some(top) = diff.process_diffs.iter().max_by_key(|p| p.delta_mem_bytes)
                    && top.delta_mem_bytes > 0
                {
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            top.key,
                            format_bytes_signed(top.delta_mem_bytes)
                        ))
                        .size(15.0)
                        .strong()
                        .color(theme.danger),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} → {}",
                            format_bytes(top.before_mem_bytes),
                            format_bytes(top.after_mem_bytes)
                        ))
                        .size(11.0)
                        .color(theme.text_dim),
                    );
                } else {
                    ui.label(RichText::new(tr!(no_ram_growth)).size(13.0).color(theme.ok));
                }
            });
            card(&mut cols[3], theme, |ui| {
                ui.label(
                    RichText::new(tr!(top_ram_freed))
                        .size(10.5)
                        .color(theme.text_faint),
                );
                if let Some(top) = diff.process_diffs.iter().min_by_key(|p| p.delta_mem_bytes)
                    && top.delta_mem_bytes < 0
                {
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            top.key,
                            format_bytes_signed(top.delta_mem_bytes)
                        ))
                        .size(15.0)
                        .strong()
                        .color(theme.ok),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{} → {}",
                            format_bytes(top.before_mem_bytes),
                            format_bytes(top.after_mem_bytes)
                        ))
                        .size(11.0)
                        .color(theme.text_dim),
                    );
                } else {
                    ui.label(
                        RichText::new(tr!(no_ram_freed))
                            .size(13.0)
                            .color(theme.text_dim),
                    );
                }
            });
        }
    });
}

fn render_diff_tree_views(
    ui: &mut Ui,
    mode: ChangeViewMode,
    diff: &SnapshotDiff,
    change: &mut ChangeModeState,
    engine: &LensEngine,
    input: ChangePanel,
    theme: &Theme,
) -> Option<ChangesAction> {
    let ChangePanel {
        compact_split,
        is_secondary,
    } = input;
    let mut action = None;
    let vtree = change.diff_vtree.clone()?;

    if vtree.nodes[vtree.root].size == 0 {
        card(ui, theme, |ui| {
            ui.label(
                RichText::new(format!(
                    tr!(no_changes_detected_between_and_fmt),
                    change.resource.label(),
                    change.metric.unit_label(),
                    diff.before_label,
                    diff.after_label
                ))
                .size(13.0)
                .color(theme.text_dim),
            );
        });
        return None;
    }

    let focus_vid = if change.current_vid < vtree.nodes.len() {
        change.current_vid
    } else {
        0
    };

    if !is_secondary {
        ui.horizontal_wrapped(|ui| {
            if pill_button(
                ui,
                ui.scope_id().with("chg_back_btn"),
                tr!(back),
                false,
                PillStyle::Subtle,
                theme,
            )
            .clicked()
                && !change.nav_back.is_empty()
                && let Some(prev) = change.nav_back.pop()
            {
                change.nav_forward.push(focus_vid);
                change.current_vid = prev;
                change.selected_vid = Some(prev);
            }

            if let Some(parent) = vtree.get(focus_vid).and_then(|n| n.parent)
                && pill_button(
                    ui,
                    ui.scope_id().with("chg_up_btn"),
                    tr!(up),
                    false,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
            {
                navigate_diff_to(change, parent);
            }

            let chain = vtree.path_to_root(focus_vid);
            for (idx, vid) in chain.iter().enumerate() {
                if idx > 0 {
                    ui.label(RichText::new("›").size(12.0).color(theme.text_faint));
                }
                if let Some(node) = vtree.get(*vid) {
                    let active = *vid == focus_vid;
                    if pill_button(
                        ui,
                        ui.scope_id().with(("chg_crumb", *vid)),
                        &node.label,
                        active,
                        PillStyle::Subtle,
                        theme,
                    )
                    .clicked()
                        && !active
                    {
                        navigate_diff_to(change, *vid);
                    }
                }
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let search_edit = egui::TextEdit::singleline(&mut change.search_filter)
                    .hint_text(tr!(filter_diff_items))
                    .desired_width(150.0);
                let resp = ui.add(search_edit);
                if change.focus_search_requested {
                    resp.request_focus();
                    change.focus_search_requested = false;
                }
            });
        });

        ui.add_space(4.0);
    }

    if !is_secondary && !ui.ctx().egui_wants_keyboard_input() {
        if matches!(mode, ChangeViewMode::Sunburst | ChangeViewMode::Treemap)
            && ui.input(|i| i.key_pressed(Key::Backspace) || i.key_pressed(Key::Escape))
            && let Some(parent) = vtree.get(focus_vid).and_then(|n| n.parent)
        {
            navigate_diff_to(change, parent);
        }
        if change.resource == ChangeResource::Disk
            && ui.input(|i| i.key_pressed(Key::Space))
            && let Some(sel) = change.selected_vid
            && let Some(node) = vtree.get(sel)
            && let Some(ref path) = node.path_hint
            && !evaluate_path_safety(path, Some(&engine.config().home)).is_protected()
        {
            action = Some(ChangesAction::CollectPath {
                path: path.clone(),
                bytes: node.after_bytes_or_size(),
            });
        }
    }

    match mode {
        ChangeViewMode::Sunburst => {
            let mut nav_target = None;
            if compact_split {
                let (nav, act) =
                    render_diff_sunburst(ui, change, &vtree, focus_vid, is_secondary, theme);
                if nav.is_some() {
                    nav_target = nav;
                }
                if act.is_some() {
                    action = act;
                }
            } else {
                ui.columns(2, |cols| {
                    let (nav, act) = render_diff_sunburst(
                        &mut cols[0],
                        change,
                        &vtree,
                        focus_vid,
                        is_secondary,
                        theme,
                    );
                    if nav.is_some() {
                        nav_target = nav;
                    }
                    if act.is_some() {
                        action = act;
                    }

                    let (side_nav, side_act) = render_diff_side_list(
                        &mut cols[1],
                        change,
                        &vtree,
                        focus_vid,
                        engine,
                        theme,
                    );
                    if side_nav.is_some() {
                        nav_target = side_nav;
                    }
                    if side_act.is_some() {
                        action = side_act;
                    }
                });
            }
            if let Some(target) = nav_target {
                navigate_diff_to(change, target);
            }
        }
        ChangeViewMode::Treemap => {
            let mut nav_target = None;
            egui::Frame::new()
                .fill(theme.surface)
                .stroke(Stroke::new(1.0_f32, theme.stroke))
                .corner_radius(cr(10.0))
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    let anim = if is_secondary {
                        &mut change.split_treemap_anim
                    } else {
                        &mut change.treemap_anim
                    };
                    let inter = paint_treemap(
                        ui,
                        heft_ui::TreeView {
                            vtree: &vtree,
                            tree_version: change.tree_version,
                            focus_vid,
                            selected_vid: change.selected_vid,
                            free_bytes: 0,
                            is_scanning: false,
                        },
                        anim,
                        change.treemap_focus_idx,
                        theme,
                    );
                    change.treemap_focus_idx = inter.focus_idx;
                    if let Some(fv) = inter.focused_vid {
                        change.selected_vid = Some(fv);
                    }
                    if let Some(h) = inter.hovered_vid {
                        change.hovered_vid = Some(h);
                    }
                    if inter.go_up
                        && let Some(parent) = vtree.get(focus_vid).and_then(|n| n.parent)
                    {
                        nav_target = Some(parent);
                    } else if let Some(cid) = inter.clicked_vid {
                        if !vtree.children_of(cid).is_empty() {
                            nav_target = Some(cid);
                        } else {
                            change.selected_vid = Some(cid);
                        }
                    }
                    if change.resource == ChangeResource::Disk
                        && let Some(col_vid) = inter.collect_vid
                        && let Some(node) = vtree.get(col_vid)
                        && let Some(p) = &node.path_hint
                    {
                        action = Some(ChangesAction::CollectPath {
                            path: p.clone(),
                            bytes: node.after_bytes_or_size(),
                        });
                    }
                });
            if let Some(target) = nav_target {
                navigate_diff_to(change, target);
            }
        }
        ChangeViewMode::Explorer => {
            if let Some(act) = render_diff_explorer(ui, change, &vtree, focus_vid, engine, theme) {
                action = Some(act);
            }
        }
        _ => {}
    }

    if !is_secondary {
        ui.add_space(2.0);
        ui.label(
            RichText::new(tr!(jk_move_hl_expand_up_enter_zoom_backspace))
                .size(10.5)
                .color(theme.text_faint),
        );
    }

    action
}

fn render_diff_sunburst(
    ui: &mut Ui,
    change: &mut ChangeModeState,
    vtree: &VirtualTree,
    focus_vid: VirtualNodeId,
    is_secondary: bool,
    theme: &Theme,
) -> (Option<VirtualNodeId>, Option<ChangesAction>) {
    let mut nav_target = None;
    let mut action = None;
    let anim = if is_secondary {
        &mut change.split_sunburst_anim
    } else {
        &mut change.sunburst_anim
    };
    let inter = paint_sunburst(
        ui,
        heft_ui::TreeView {
            vtree,
            tree_version: change.tree_version,
            focus_vid,
            selected_vid: change.selected_vid,
            free_bytes: 0,
            is_scanning: false,
        },
        anim,
        change.hovered_sunburst_key,
        theme,
    );
    change.hovered_sunburst_key = inter.hovered_key;
    if let Some(h) = inter.hovered_vid {
        change.hovered_vid = Some(h);
        change.selected_vid = Some(h);
    }
    if inter.go_up
        && let Some(parent) = vtree.get(focus_vid).and_then(|n| n.parent)
    {
        nav_target = Some(parent);
    } else if let Some(cid) = inter.clicked_vid {
        if !vtree.children_of(cid).is_empty() {
            nav_target = Some(cid);
        } else {
            change.selected_vid = Some(cid);
        }
    }
    if change.resource == ChangeResource::Disk
        && let Some(col_vid) = inter.collect_vid
        && let Some(node) = vtree.get(col_vid)
        && let Some(p) = &node.path_hint
    {
        action = Some(ChangesAction::CollectPath {
            path: p.clone(),
            bytes: node.after_bytes_or_size(),
        });
    }
    (nav_target, action)
}

fn render_diff_side_list(
    ui: &mut Ui,
    change: &mut ChangeModeState,
    vtree: &VirtualTree,
    focus_vid: VirtualNodeId,
    engine: &LensEngine,
    theme: &Theme,
) -> (Option<VirtualNodeId>, Option<ChangesAction>) {
    let mut nav_target = None;
    let mut action = None;

    let list_vid = change
        .hovered_vid
        .filter(|&id| !vtree.children_of(id).is_empty())
        .unwrap_or(focus_vid);
    let Some(parent_node) = vtree.get(list_vid) else {
        return (None, None);
    };
    let total = parent_node.size.max(1);
    let q = change.search_filter.trim().to_lowercase();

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
                let delta = parse_delta(parent_node);
                ui.label(
                    RichText::new(format_node_delta(parent_node, delta))
                        .size(12.5)
                        .strong()
                        .color(delta_color(delta, theme)),
                );
            });
            ui.separator();

            egui::ScrollArea::vertical()
                .id_salt("chg_side_list_scroll")
                .max_height(380.0)
                .show(ui, |ui| {
                    for &cid in vtree.children_of(list_vid) {
                        let node = &vtree.nodes[cid];
                        if !q.is_empty()
                            && !node.label.to_lowercase().contains(&q)
                            && !node.address.to_lowercase().contains(&q)
                        {
                            continue;
                        }
                        let pct = node.size as f64 / total as f64 * 100.0;
                        let selected = change.selected_vid == Some(cid);
                        let delta = parse_delta(node);
                        let (before_b, after_b) = parse_before_after(node);

                        ui.horizontal(|ui| {
                            if let Some(st) = node.marks.get("status") {
                                badge(
                                    ui,
                                    st,
                                    with_alpha(delta_color(delta, theme), 0.18),
                                    delta_color(delta, theme),
                                );
                            }
                            let label_text = RichText::new(&node.label)
                                .size(12.0)
                                .color(if selected { theme.accent } else { theme.text });
                            let resp = ui.selectable_label(selected, label_text);
                            if resp.clicked() {
                                if !vtree.children_of(cid).is_empty() {
                                    nav_target = Some(cid);
                                } else {
                                    change.selected_vid = Some(cid);
                                }
                            }
                            if resp.hovered() {
                                change.hovered_vid = Some(cid);
                            }

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if change.resource == ChangeResource::Disk
                                        && let Some(ref p) = node.path_hint
                                        && !evaluate_path_safety(p, Some(&engine.config().home))
                                            .is_protected()
                                        && pill_button(
                                            ui,
                                            ui.scope_id().with(("chg_side_col", cid)),
                                            "+",
                                            false,
                                            PillStyle::Subtle,
                                            theme,
                                        )
                                        .on_hover_text(tr!(stage_to_collector))
                                        .clicked()
                                    {
                                        action = Some(ChangesAction::CollectPath {
                                            path: p.clone(),
                                            bytes: node.after_bytes_or_size(),
                                        });
                                    }
                                    ui.label(
                                        RichText::new(format!("{pct:>4.1}%"))
                                            .size(11.0)
                                            .color(theme.text_dim),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} ({})",
                                            format_node_delta(node, delta),
                                            format_node_pair(node, before_b, after_b),
                                        ))
                                        .size(11.0)
                                        .color(delta_color(delta, theme)),
                                    );
                                },
                            );
                        });
                    }
                });
        });

    (nav_target, action)
}

fn render_diff_explorer(
    ui: &mut Ui,
    change: &mut ChangeModeState,
    vtree: &VirtualTree,
    focus_vid: VirtualNodeId,
    engine: &LensEngine,
    theme: &Theme,
) -> Option<ChangesAction> {
    let mut action = None;
    let total_root = vtree.get(focus_vid).map_or(1, |n| n.size.max(1));
    let q = change.search_filter.trim().to_lowercase();

    #[derive(Clone)]
    struct FlatRow {
        vid: VirtualNodeId,
        depth: usize,
        has_children: bool,
        expanded: bool,
    }

    let mut rows = Vec::new();
    fn walk(
        vtree: &VirtualTree,
        vid: VirtualNodeId,
        depth: usize,
        sort: ExplorerSort,
        expanded_set: &std::collections::HashSet<String>,
        q: &str,
        out: &mut Vec<FlatRow>,
    ) {
        let mut children: Vec<VirtualNodeId> = vtree.children_of(vid).to_vec();
        match sort {
            ExplorerSort::SizeDesc => {
                children.sort_by(|&a, &b| vtree.nodes[b].size.cmp(&vtree.nodes[a].size))
            }
            ExplorerSort::NameAsc => children.sort_by(|&a, &b| {
                vtree.nodes[a]
                    .label
                    .to_lowercase()
                    .cmp(&vtree.nodes[b].label.to_lowercase())
            }),
            ExplorerSort::ItemsDesc => {
                children.sort_by(|&a, &b| vtree.nodes[b].item_count.cmp(&vtree.nodes[a].item_count))
            }
        }
        for cid in children {
            let node = &vtree.nodes[cid];
            if !q.is_empty()
                && !node.label.to_lowercase().contains(q)
                && !node.address.to_lowercase().contains(q)
            {
                continue;
            }
            let has_children = !node.children.is_empty();
            let expanded = expanded_set.contains(&node.address);
            out.push(FlatRow {
                vid: cid,
                depth,
                has_children,
                expanded,
            });
            if expanded && has_children {
                walk(vtree, cid, depth + 1, sort, expanded_set, q, out);
            }
        }
    }
    walk(
        vtree,
        focus_vid,
        0,
        change.explorer_sort,
        &change.expanded_addresses,
        &q,
        &mut rows,
    );

    if change
        .selected_vid
        .is_none_or(|sel| !rows.iter().any(|r| r.vid == sel))
        && let Some(first) = rows.first()
    {
        change.selected_vid = Some(first.vid);
    }

    let mut scroll_to_sel = false;
    let mut nav_target = None;
    if !ui.ctx().egui_wants_keyboard_input() && !rows.is_empty() {
        let cur_idx = change
            .selected_vid
            .and_then(|sel| rows.iter().position(|r| r.vid == sel))
            .unwrap_or(0);
        if ui.input(|i| i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::J)) {
            let next = (cur_idx + 1).min(rows.len() - 1);
            change.selected_vid = Some(rows[next].vid);
            scroll_to_sel = true;
        }
        if ui.input(|i| i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::K)) {
            let prev = cur_idx.saturating_sub(1);
            change.selected_vid = Some(rows[prev].vid);
            scroll_to_sel = true;
        }
        if ui.input(|i| i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::L)) {
            let row = &rows[cur_idx];
            if row.has_children {
                let addr = vtree.nodes[row.vid].address.clone();
                if !row.expanded {
                    change.expanded_addresses.insert(addr);
                } else {
                    nav_target = Some(row.vid);
                }
            }
        }
        if ui.input(|i| i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::H)) {
            let row = &rows[cur_idx];
            let node = &vtree.nodes[row.vid];
            if row.expanded {
                change.expanded_addresses.remove(&node.address);
            } else if let Some(parent) = node.parent {
                if parent != focus_vid {
                    change.selected_vid = Some(parent);
                    scroll_to_sel = true;
                } else if let Some(up) = vtree.get(focus_vid).and_then(|n| n.parent) {
                    nav_target = Some(up);
                }
            }
        }
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            let row = &rows[cur_idx];
            if row.has_children {
                nav_target = Some(row.vid);
            }
        }
        if ui.input(|i| i.key_pressed(Key::Backspace) || i.key_pressed(Key::Escape))
            && let Some(up) = vtree.get(focus_vid).and_then(|n| n.parent)
        {
            nav_target = Some(up);
        }
    }

    card(ui, theme, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr!(sort)).size(11.0).color(theme.text_dim));
            for (s, lbl) in [
                (ExplorerSort::SizeDesc, tr!(delta)),
                (ExplorerSort::NameAsc, tr!(name)),
                (ExplorerSort::ItemsDesc, tr!(items)),
            ] {
                if pill_button(
                    ui,
                    ui.scope_id().with(("chg_exp_sort", lbl)),
                    lbl,
                    change.explorer_sort == s,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                {
                    change.explorer_sort = s;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if pill_button(
                    ui,
                    ui.scope_id().with("chg_collapse_all"),
                    tr!(collapse),
                    false,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                {
                    change.expanded_addresses.clear();
                }
                if pill_button(
                    ui,
                    ui.scope_id().with("chg_expand_top"),
                    tr!(expand_top),
                    false,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                {
                    for &cid in vtree.children_of(focus_vid).iter().take(12) {
                        change
                            .expanded_addresses
                            .insert(vtree.nodes[cid].address.clone());
                    }
                }
            });
        });
        ui.separator();

        egui::ScrollArea::vertical()
            .id_salt("chg_explorer_scroll")
            .max_height(420.0)
            .show(ui, |ui| {
                for row in &rows {
                    let node = &vtree.nodes[row.vid];
                    let selected = change.selected_vid == Some(row.vid);
                    let delta = parse_delta(node);
                    let (before_b, after_b) = parse_before_after(node);
                    let pct = node.size as f64 / total_root as f64 * 100.0;
                    let dcol = delta_color(delta, theme);

                    let row_resp = ui.horizontal(|ui| {
                        ui.add_space((row.depth as f32) * 16.0);
                        if row.has_children {
                            let tri = if row.expanded { "▾" } else { "▸" };
                            if ui.small_button(tri).clicked() {
                                if row.expanded {
                                    change.expanded_addresses.remove(&node.address);
                                } else {
                                    change.expanded_addresses.insert(node.address.clone());
                                }
                            }
                        } else {
                            ui.add_space(18.0);
                        }

                        if let Some(st) = node.marks.get("status") {
                            badge(ui, st, with_alpha(dcol, 0.16), dcol);
                        }

                        let lbl_resp = ui.selectable_label(
                            selected,
                            RichText::new(&node.label).size(12.0).color(if selected {
                                theme.accent
                            } else {
                                theme.text
                            }),
                        );
                        if lbl_resp.clicked() {
                            change.selected_vid = Some(row.vid);
                        }
                        if lbl_resp.double_clicked() && row.has_children {
                            nav_target = Some(row.vid);
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if change.resource == ChangeResource::Disk
                                && let Some(ref path) = node.path_hint
                                && !evaluate_path_safety(path, Some(&engine.config().home))
                                    .is_protected()
                                && pill_button(
                                    ui,
                                    ui.scope_id().with(("chg_exp_col", row.vid)),
                                    "+",
                                    false,
                                    PillStyle::Subtle,
                                    theme,
                                )
                                .on_hover_text(tr!(stage_to_collector))
                                .clicked()
                            {
                                action = Some(ChangesAction::CollectPath {
                                    path: path.clone(),
                                    bytes: node.after_bytes_or_size(),
                                });
                            }
                            ui.label(
                                RichText::new(format!("{pct:>4.1}%"))
                                    .size(11.0)
                                    .color(theme.text_dim),
                            );
                            ui.label(
                                RichText::new(format_node_pair(node, before_b, after_b))
                                    .size(11.0)
                                    .color(theme.text_faint),
                            );
                            ui.label(
                                RichText::new(format!("{:>10}", format_node_delta(node, delta)))
                                    .size(12.0)
                                    .strong()
                                    .color(dcol),
                            );
                        });
                    });

                    if selected && scroll_to_sel {
                        row_resp.response.scroll_to_me(Some(egui::Align::Center));
                    }
                }
            });
    });

    if let Some(target) = nav_target {
        navigate_diff_to(change, target);
    }

    action
}

fn render_delta_table(
    ui: &mut Ui,
    diff: &SnapshotDiff,
    change: &mut ChangeModeState,
    engine: &LensEngine,
    theme: &Theme,
) -> Option<ChangesAction> {
    let mut action = None;
    let q = change.search_filter.trim().to_lowercase();

    card(ui, theme, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr!(top_changed_paths))
                    .size(13.5)
                    .strong()
                    .color(theme.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ed = egui::TextEdit::singleline(&mut change.search_filter)
                    .hint_text(tr!(filter_changed_paths))
                    .desired_width(220.0);
                let resp = ui.add(ed);
                if change.focus_search_requested {
                    resp.request_focus();
                    change.focus_search_requested = false;
                }
            });
        });
        ui.separator();

        let filtered: Vec<&DiffEntry> = diff
            .entries
            .iter()
            .filter(|e| change.metric.select_value(e.delta_bytes) > 0)
            .filter(|e| q.is_empty() || e.path.to_lowercase().contains(&q))
            .take(500)
            .collect();

        if filtered.is_empty() {
            ui.label(
                RichText::new(tr!(no_matching_path_changes))
                    .size(12.5)
                    .color(theme.text_dim),
            );
            return;
        }

        egui::ScrollArea::vertical()
            .id_salt("chg_delta_table_scroll")
            .max_height(460.0)
            .show(ui, |ui| {
                for (idx, entry) in filtered.iter().enumerate() {
                    let col = status_color(entry.status, theme);
                    ui.horizontal(|ui| {
                        badge(ui, entry.status.badge(), with_alpha(col, 0.16), col);
                        ui.label(
                            RichText::new(format!(
                                "{:>10}",
                                format_bytes_signed(entry.delta_bytes)
                            ))
                            .size(12.0)
                            .strong()
                            .color(col),
                        );
                        ui.label(
                            RichText::new(format!(
                                "({} → {})",
                                format_bytes(entry.before_bytes),
                                format_bytes(entry.after_bytes)
                            ))
                            .size(11.0)
                            .color(theme.text_dim),
                        );
                        ui.label(RichText::new(&entry.path).size(12.0).color(theme.text));

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if entry.after_bytes > 0
                                && !evaluate_path_safety(&entry.path, Some(&engine.config().home))
                                    .is_protected()
                                && pill_button(
                                    ui,
                                    ui.scope_id().with(("chg_tbl_col", idx)),
                                    tr!(collect),
                                    false,
                                    PillStyle::Subtle,
                                    theme,
                                )
                                .clicked()
                            {
                                action = Some(ChangesAction::CollectPath {
                                    path: entry.path.clone(),
                                    bytes: entry.after_bytes,
                                });
                            }
                            if entry.delta_files != 0 {
                                ui.label(
                                    RichText::new(format!(tr!(files_fmt), entry.delta_files))
                                        .size(11.0)
                                        .color(theme.text_faint),
                                );
                            }
                        });
                    });
                }
            });
    });

    action
}

fn render_process_changes(
    ui: &mut Ui,
    diff: &SnapshotDiff,
    search_filter: &mut String,
    theme: &Theme,
) {
    let q = search_filter.trim().to_lowercase();
    card(ui, theme, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr!(process_cpu_memory_changes))
                    .size(13.5)
                    .strong()
                    .color(theme.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::TextEdit::singleline(search_filter)
                        .hint_text(tr!(filter_process))
                        .desired_width(180.0),
                );
            });
        });
        ui.separator();

        if diff.process_diffs.is_empty() {
            ui.label(
                RichText::new(tr!(no_process_telemetry_deltas_available_both_baseline_and))
                    .size(12.5)
                    .color(theme.text_dim),
            );
            return;
        }

        egui::ScrollArea::vertical()
            .id_salt("chg_proc_scroll")
            .max_height(460.0)
            .show(ui, |ui| {
                for p in diff
                    .process_diffs
                    .iter()
                    .filter(|p| q.is_empty() || p.key.to_lowercase().contains(&q))
                    .take(250)
                {
                    let col = status_color(p.status, theme);
                    ui.horizontal(|ui| {
                        badge(ui, p.status.badge(), with_alpha(col, 0.16), col);
                        ui.label(RichText::new(&p.key).size(12.5).strong().color(theme.text));
                        ui.label(
                            RichText::new(format!(tr!(procs_fmt), p.before_count, p.after_count))
                                .size(11.0)
                                .color(theme.text_faint),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!(
                                    tr!(ram_fmt_2),
                                    format_bytes_signed(p.delta_mem_bytes),
                                    format_bytes(p.before_mem_bytes),
                                    format_bytes(p.after_mem_bytes)
                                ))
                                .size(11.5)
                                .color(delta_color(p.delta_mem_bytes, theme)),
                            );
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new(format!(
                                    tr!(cpu_fmt_2),
                                    p.delta_cpu_pct, p.before_cpu_pct, p.after_cpu_pct
                                ))
                                .size(11.5)
                                .color(if p.delta_cpu_pct > 1.0 {
                                    theme.warn
                                } else if p.delta_cpu_pct < -1.0 {
                                    theme.ok
                                } else {
                                    theme.text_dim
                                }),
                            );
                        });
                    });
                }
            });
    });
}

fn navigate_diff_to(change: &mut ChangeModeState, vid: VirtualNodeId) {
    if vid != change.current_vid {
        change.nav_back.push(change.current_vid);
        change.nav_forward.clear();
        change.current_vid = vid;
        change.selected_vid = Some(vid);
        change.treemap_focus_idx = 0;
    }
}

fn parse_delta(node: &VirtualNode) -> i64 {
    node.marks
        .get("delta")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(node.secondary_metric as i64)
}

fn parse_before_after(node: &VirtualNode) -> (u64, u64) {
    let b = node
        .marks
        .get("before")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let a = node
        .marks
        .get("after")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(node.size);
    (b, a)
}

fn format_node_delta(node: &VirtualNode, delta: i64) -> String {
    if node.marks.get("unit").is_some_and(|u| u == "milli_pct") {
        format!("{:+.1}%", delta as f64 / 100.0)
    } else {
        format_bytes_signed(delta)
    }
}

fn format_node_pair(node: &VirtualNode, before: u64, after: u64) -> String {
    if node.marks.get("unit").is_some_and(|u| u == "milli_pct") {
        format!("{:.1}%→{:.1}%", before as f64 / 100.0, after as f64 / 100.0)
    } else {
        format!("{}→{}", format_bytes(before), format_bytes(after))
    }
}

trait NodeAfterExt {
    fn after_bytes_or_size(&self) -> u64;
}

impl NodeAfterExt for VirtualNode {
    fn after_bytes_or_size(&self) -> u64 {
        self.marks
            .get("after")
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(self.size)
    }
}

fn delta_color(delta: i64, theme: &Theme) -> egui::Color32 {
    if delta > 0 {
        theme.danger
    } else if delta < 0 {
        theme.ok
    } else {
        theme.text_dim
    }
}

fn status_color(status: DiffStatus, theme: &Theme) -> egui::Color32 {
    match status {
        DiffStatus::Added => theme.accent,
        DiffStatus::Grew => theme.danger,
        DiffStatus::Shrank => theme.ok,
        DiffStatus::Removed => theme.ok,
        DiffStatus::Unchanged => theme.text_dim,
    }
}

fn format_timestamp(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.format(tr!(y_m_d_h_m)).to_string())
        .unwrap_or_else(|| ms.to_string())
}

fn format_meta_metrics(m: &SnapshotMeta) -> String {
    let mut parts = Vec::new();
    if m.includes_disk() {
        parts.push(format!("{} · {}", m.root_path, format_bytes(m.total_bytes)));
    }
    if m.includes_cpu()
        && let Some(c) = m.cpu_pct
    {
        parts.push(format!(tr!(cpu_fmt_3), c = c));
    }
    if m.includes_memory()
        && let Some(mem) = m.mem_used_bytes
    {
        parts.push(format!(tr!(ram_fmt), format_bytes(mem)));
    }
    parts.join(" · ")
}

fn format_meta_short(m: &SnapshotMeta) -> String {
    let badges = m.scope_badges().join("+");
    let primary = if m.includes_disk() {
        format_bytes(m.total_bytes)
    } else if let Some(mem) = m.mem_used_bytes {
        format!(tr!(ram_fmt), format_bytes(mem))
    } else if let Some(c) = m.cpu_pct {
        format!(tr!(cpu_fmt_3), c = c)
    } else {
        tr!(snapshot).to_string()
    };
    format!(
        "[{}] {} · {} ({})",
        badges,
        m.label,
        primary,
        format_timestamp(m.created_at_ms)
    )
}

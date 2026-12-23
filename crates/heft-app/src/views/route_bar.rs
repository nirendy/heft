use crate::state::{
    HostRuntimeState, PaneState, ResourceTab, RouteMode, incompatible_route_dimensions,
};
use egui::{self, Color32, RichText, Stroke, Ui};
use heft_core::format::format_bytes;
use heft_core::tree::VirtualNodeKind;
use heft_lenses::{LensConfig, ResourceKind};
use heft_ui::tr;
use heft_ui::{PillStyle, Theme, badge, cr, pill_button, with_alpha};

pub enum RouteBarAction {
    None,
    RouteChanged,
    StartScan(String),
    CancelScan,
    SaveView(String),
    ApplySavedView(String),
}

pub fn render_route_bar(
    ui: &mut Ui,
    pane: &mut PaneState,
    host: &HostRuntimeState,
    lens_cfg: &LensConfig,
    save_view_name: &mut String,
    theme: &Theme,
) -> RouteBarAction {
    let mut action = RouteBarAction::None;

    egui::Frame::new()
        .fill(with_alpha(theme.surface, 0.88))
        .stroke(Stroke::new(1.0_f32, theme.stroke))
        .corner_radius(cr(10.0))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let is_path = matches!(pane.route_mode, RouteMode::Path);
                if pill_button(
                    ui,
                    ui.scope_id().with("mode_path"),
                    tr!(path),
                    is_path,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                    && !is_path
                {
                    pane.route_mode = RouteMode::Path;
                    pane.active_saved_view = None;
                    action = RouteBarAction::RouteChanged;
                }

                if pill_button(
                    ui,
                    ui.scope_id().with("mode_lens"),
                    tr!(multi_lens),
                    !is_path,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                    && is_path
                {
                    pane.route_mode = RouteMode::Lens(pane.resource_tab.default_route());
                    action = RouteBarAction::RouteChanged;
                }

                if let RouteMode::Lens(ref mut route) = pane.route_mode {
                    ui.separator();
                    ui.label(RichText::new(tr!(route)).size(11.5).color(theme.text_dim));

                    let mut swap_idx: Option<(usize, usize)> = None;
                    let mut remove_idx: Option<usize> = None;

                    let len = route.arrange.len();
                    for (idx, dim) in route.arrange.iter().enumerate() {
                        if idx > 0 {
                            ui.label(RichText::new("→").color(theme.text_faint));
                        }
                        let col = theme.key_color(dim, 0);
                        egui::Frame::new()
                            .fill(with_alpha(col, 0.22))
                            .stroke(Stroke::new(1.0_f32, with_alpha(col, 0.65)))
                            .corner_radius(cr(12.0))
                            .inner_margin(egui::Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    ui.label(
                                        RichText::new(dim).size(12.0).strong().color(theme.text),
                                    );
                                    if idx > 0
                                        && ui
                                            .small_button("◀")
                                            .on_hover_text(tr!(move_earlier_in_route))
                                            .clicked()
                                    {
                                        swap_idx = Some((idx - 1, idx));
                                    }
                                    if idx + 1 < len
                                        && ui
                                            .small_button("▶")
                                            .on_hover_text(tr!(move_later_in_route))
                                            .clicked()
                                    {
                                        swap_idx = Some((idx, idx + 1));
                                    }
                                    if ui
                                        .small_button("×")
                                        .on_hover_text(tr!(remove_dimension_from_route))
                                        .clicked()
                                    {
                                        remove_idx = Some(idx);
                                    }
                                });
                            });
                    }

                    if let Some((a, b)) = swap_idx {
                        route.arrange.swap(a, b);
                        pane.active_saved_view = None;
                        action = RouteBarAction::RouteChanged;
                    }
                    if let Some(rm) = remove_idx {
                        route.arrange.remove(rm);
                        pane.active_saved_view = None;
                        action = RouteBarAction::RouteChanged;
                    }

                    ui.label(RichText::new("→").color(theme.text_faint));
                    badge(
                        ui,
                        if matches!(pane.resource_tab, ResourceTab::Cpu | ResourceTab::Memory) {
                            tr!(processes)
                        } else {
                            tr!(paths)
                        },
                        theme.surface_hi,
                        theme.text_dim,
                    );

                    let target_res = match pane.resource_tab {
                        ResourceTab::Cpu => ResourceKind::Cpu,
                        ResourceTab::Memory => ResourceKind::Memory,
                        _ => ResourceKind::Disk,
                    };
                    egui::ComboBox::from_id_salt(ui.scope_id().with("add_dim_combo"))
                        .selected_text(tr!(dim))
                        .width(96.0)
                        .show_ui(ui, |ui| {
                            for dim in &lens_cfg.dimensions {
                                let allowed = dim.policy.resources.is_empty()
                                    || dim.policy.resources.contains(&target_res);
                                if allowed
                                    && !route.arrange.contains(&dim.dimension)
                                    && ui.selectable_label(false, &dim.dimension).clicked()
                                {
                                    route.arrange.push(dim.dimension.clone());
                                    pane.active_saved_view = None;
                                    action = RouteBarAction::RouteChanged;
                                }
                            }
                        });

                    let mut clear_filter: Option<String> = None;
                    for (dim, mark) in &route.filters {
                        let m_label = mark.as_deref().unwrap_or(tr!(unmarked));
                        let chip_text = format!("{dim} = {m_label} ×");
                        if ui
                            .button(RichText::new(chip_text).size(11.5).color(theme.warn))
                            .on_hover_text(tr!(click_to_clear_filter))
                            .clicked()
                        {
                            clear_filter = Some(dim.clone());
                        }
                    }
                    if let Some(fdim) = clear_filter {
                        route.filters.remove(&fdim);
                        pane.active_saved_view = None;
                        action = RouteBarAction::RouteChanged;
                    }

                    if let Some(resource) = pane.resource_tab.resource_kind() {
                        let foreign = incompatible_route_dimensions(route, lens_cfg, resource);
                        if !foreign.is_empty() {
                            ui.label(
                                RichText::new(format!(
                                    tr!(dimensions_not_tracked_for_fmt),
                                    resource = pane.resource_tab.label(),
                                    dims = foreign.join(", ")
                                ))
                                .size(11.5)
                                .color(theme.warn),
                            )
                            .on_hover_text(tr!(dimensions_not_tracked_hint));
                        }
                    }
                    if let Some(ref focus) = pane.carried_focus
                        && focus.from != pane.resource_tab
                    {
                        ui.label(
                            RichText::new(format!(
                                tr!(carried_focus_missing_fmt),
                                label = focus.label,
                                from = focus.from.label()
                            ))
                            .size(11.5)
                            .color(theme.warn),
                        )
                        .on_hover_text(tr!(carried_focus_missing_hint));
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if matches!(pane.route_mode, RouteMode::Lens(_)) {
                        if ui.button(tr!(save_view)).clicked() && !save_view_name.trim().is_empty()
                        {
                            action = RouteBarAction::SaveView(save_view_name.trim().to_string());
                        }
                        ui.add(
                            egui::TextEdit::singleline(save_view_name)
                                .hint_text(tr!(view_name))
                                .desired_width(100.0),
                        );
                    }

                    let view_label = pane
                        .active_saved_view
                        .as_deref()
                        .unwrap_or(tr!(saved_views));
                    egui::ComboBox::from_id_salt(ui.scope_id().with("saved_views_combo"))
                        .selected_text(view_label)
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for view in &lens_cfg.views {
                                let selected =
                                    pane.active_saved_view.as_deref() == Some(view.name.as_str());
                                if ui
                                    .selectable_label(selected, &view.name)
                                    .on_hover_text(&view.description)
                                    .clicked()
                                {
                                    action = RouteBarAction::ApplySavedView(view.name.clone());
                                }
                            }
                        });
                });
            });

            if pane.resource_tab == ResourceTab::Disk {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!pane.nav_back.is_empty(), egui::Button::new("◀"))
                        .clicked()
                    {
                        pane.go_back();
                    }
                    if ui
                        .add_enabled(!pane.nav_forward.is_empty(), egui::Button::new("▶"))
                        .clicked()
                    {
                        pane.go_forward();
                    }

                    if let Some(ref vtree) = pane.virtual_tree {
                        let chain = vtree.path_to_root(pane.current_vid);
                        let mut jump_vid = None;
                        egui::ScrollArea::horizontal()
                            .id_salt(ui.scope_id().with("breadcrumbs_scroll"))
                            .max_width((ui.available_width() - 390.0).max(48.0))
                            .max_height(24.0)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    for (idx, &vid) in chain.iter().enumerate() {
                                        if idx > 0 {
                                            ui.label(RichText::new("›").color(theme.text_faint));
                                        }
                                        let node = &vtree.nodes[vid];
                                        let is_last = idx + 1 == chain.len();
                                        let text_col = match &node.kind {
                                            VirtualNodeKind::DimensionBucket { .. } => theme.accent,
                                            _ if is_last => theme.text,
                                            _ => theme.text_dim,
                                        };
                                        if ui
                                            .selectable_label(
                                                is_last,
                                                RichText::new(&node.label)
                                                    .size(12.0)
                                                    .color(text_col),
                                            )
                                            .clicked()
                                        {
                                            jump_vid = Some(vid);
                                        }
                                    }
                                });
                            });
                        if let Some(vid) = jump_vid {
                            pane.navigate_to(vid);
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let scanning = host.scan.running();

                        if scanning {
                            if pill_button(
                                ui,
                                ui.scope_id().with("cancel_scan_btn"),
                                tr!(cancel),
                                false,
                                PillStyle::Danger,
                                theme,
                            )
                            .clicked()
                            {
                                action = RouteBarAction::CancelScan;
                            }
                            let (files, bytes, _) = host.scan.progress();
                            ui.spinner();
                            ui.label(
                                RichText::new(format!(
                                    tr!(files_fmt_3),
                                    format_bytes(bytes),
                                    files = files
                                ))
                                .size(11.5)
                                .color(theme.accent),
                            );
                        } else {
                            if pill_button(
                                ui,
                                ui.scope_id().with("start_scan_btn"),
                                tr!(scan),
                                false,
                                PillStyle::Primary,
                                theme,
                            )
                            .clicked()
                            {
                                action = RouteBarAction::StartScan(pane.scan_path_input.clone());
                            }
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut pane.scan_path_input)
                                    .hint_text(tr!(path_to_scan))
                                    .desired_width(185.0),
                            );
                            let resp = resp
                                .on_hover_text(format!(tr!(scan_scope_fmt), pane.scan_path_input));
                            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                action = RouteBarAction::StartScan(pane.scan_path_input.clone());
                            }
                            if let Some(sample) = host.telemetry_history.latest()
                                && !sample.volumes.is_empty()
                            {
                                egui::ComboBox::from_id_salt(("scan_volume", &pane.host_id))
                                    .selected_text(tr!(volumes))
                                    .width(92.0)
                                    .show_ui(ui, |ui| {
                                        if sample.volumes.len() > 1 {
                                            ui.set_max_width(380.0);
                                            ui.small(tr!(shared_space_note));
                                            ui.separator();
                                        }
                                        for volume in &sample.volumes {
                                            let label = format!(
                                                tr!(volume_choice_fmt),
                                                volume.mount_point,
                                                format_bytes(volume.available_bytes),
                                                format_bytes(volume.total_bytes)
                                            );
                                            if ui
                                                .selectable_label(
                                                    pane.scan_path_input == volume.mount_point,
                                                    label,
                                                )
                                                .clicked()
                                            {
                                                pane.scan_path_input
                                                    .clone_from(&volume.mount_point);
                                            }
                                        }
                                    });
                            }
                        }

                        if let Some(ref vtree) = pane.virtual_tree
                            && let Some(cur_node) = vtree.get(pane.current_vid)
                            && let VirtualNodeKind::DimensionBucket { dimension, mark } =
                                &cur_node.kind
                            && ui
                                .button(
                                    RichText::new(format!(
                                        tr!(filter_fmt),
                                        dimension,
                                        mark.as_deref().unwrap_or(tr!(unmarked))
                                    ))
                                    .size(11.5)
                                    .color(Color32::from_rgb(245, 180, 65)),
                                )
                                .on_hover_text(tr!(pin_this_mark_as_an_active_filter_across))
                                .clicked()
                            && let RouteMode::Lens(ref mut route) = pane.route_mode
                        {
                            route.filters.insert(dimension.clone(), mark.clone());
                            action = RouteBarAction::RouteChanged;
                        }
                    });
                });
            }
        });

    action
}

use crate::settings::{AppSettings, Meter, default_settings_path};
use crate::state::{DiskViewMode, HostRuntimeState, ResourceTab, SettingsSection};
use egui::{self, CornerRadius, RichText, Stroke, Ui, Vec2};
use heft_core::HostId;
use heft_remote::AgentStatus;
use heft_remote::HostKind;
use heft_ui::tr;
use heft_ui::{
    IconKind, PillStyle, Theme, ThemeKind, badge, card, cr, icon_button, icon_pill_button,
    pill_button, theme_for, with_alpha,
};
use std::collections::HashMap;

pub enum SettingsAction {
    None,
    SettingsChanged,
    ThemeSelected(ThemeKind),
    ReloadStoragePaths,
    OpenAddSshModal,
    OpenAddExclusionModal,
    RemoveCustomHost(HostId),
    SetHostVisible(HostId, bool),
    ProvisionHost(HostId),
    RediscoverHosts,
    ResetDefaults,
}

fn setting_row(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    theme: &Theme,
    add_control: impl FnOnce(&mut Ui),
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(12.5).color(theme.text));
            if !subtitle.is_empty() {
                ui.label(RichText::new(subtitle).size(11.0).color(theme.text_dim));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            add_control(ui);
        });
    });
}

fn toggle_switch(ui: &mut Ui, on: &mut bool, theme: &Theme) -> bool {
    let desired = Vec2::new(34.0, 19.0);
    let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let changed = resp.clicked();
    if changed {
        *on = !*on;
    }
    let anim = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
    let track_fill = if *on { theme.accent } else { theme.surface_hi };
    let border = if *on { theme.accent } else { theme.stroke };
    let p = ui.painter();
    p.rect_filled(rect, cr(10.0), track_fill);
    p.rect_stroke(
        rect,
        cr(10.0),
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    let knob_r = 6.8;
    let x = egui::lerp((rect.left() + 9.5)..=(rect.right() - 9.5), anim);
    p.circle_filled(
        egui::Pos2::new(x, rect.center().y),
        knob_r,
        if theme.dark || *on {
            egui::Color32::WHITE
        } else {
            theme.text
        },
    );
    changed
}

pub fn render_settings_view(
    ui: &mut Ui,
    section: &mut SettingsSection,
    settings: &mut AppSettings,
    hosts_order: &[HostId],
    hosts: &HashMap<HostId, HostRuntimeState>,
    theme: &Theme,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(tr!(settings))
                .size(18.0)
                .strong()
                .color(theme.text),
        );
        ui.label(
            RichText::new(format!("{}", default_settings_path().display()))
                .monospace()
                .size(11.0)
                .color(theme.text_faint),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if pill_button(
                ui,
                ui.scope_id().with("settings_reset_btn"),
                tr!(reset_defaults),
                false,
                PillStyle::Danger,
                theme,
            )
            .clicked()
            {
                action = SettingsAction::ResetDefaults;
            }
            badge(ui, tr!(saved), with_alpha(theme.ok, 0.16), theme.ok);
        });
    });
    ui.add_space(8.0);

    let avail = ui.available_size();
    let nav_w = 200.0_f32;
    let body_w = (avail.x - nav_w - 14.0).max(280.0);

    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            Vec2::new(nav_w, avail.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                card(ui, theme, |ui| {
                    for sec in SettingsSection::ALL {
                        let active = *section == sec;
                        let icon = match sec {
                            SettingsSection::General => IconKind::Palette,
                            SettingsSection::Hosts => IconKind::HostRemote,
                            SettingsSection::Storage => IconKind::Folder,
                            SettingsSection::Scanner => IconKind::Shield,
                            SettingsSection::Telemetry => IconKind::Bell,
                        };
                        if icon_pill_button(
                            ui,
                            ui.scope_id().with(("settings_sec", sec.label())),
                            icon,
                            sec.label(),
                            active,
                            PillStyle::Ghost,
                            theme,
                        )
                        .clicked()
                        {
                            *section = sec;
                        }
                        ui.add_space(2.0);
                    }
                });
            },
        );

        ui.allocate_ui_with_layout(
            Vec2::new(body_w, avail.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("settings_detail_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| match *section {
                        SettingsSection::General => {
                            action = render_general_section(ui, settings, theme);
                        }
                        SettingsSection::Hosts => {
                            action = render_hosts_section(ui, settings, hosts_order, hosts, theme);
                        }
                        SettingsSection::Storage => {
                            action = render_storage_section(ui, settings, theme);
                        }
                        SettingsSection::Scanner => {
                            action = render_scanner_section(ui, settings, theme);
                        }
                        SettingsSection::Telemetry => {
                            action = render_telemetry_section(ui, settings, theme);
                        }
                    });
            },
        );
    });

    action
}

fn render_menu_bar_card(ui: &mut Ui, settings: &mut AppSettings, theme: &Theme) -> bool {
    let bar = &mut settings.menu_bar;
    let before = bar.clone();
    card(ui, theme, |ui| {
        ui.label(
            RichText::new(tr!(menu_bar))
                .size(14.0)
                .strong()
                .color(theme.text),
        );
        ui.separator();
        let (title, note) = (tr!(menu_bar_show), tr!(menu_bar_show_note));
        setting_row(ui, title, note, theme, |ui| {
            toggle_switch(ui, &mut bar.enabled, theme);
        });
        if !bar.enabled {
            return;
        }
        ui.separator();
        let (title, note) = (tr!(menu_bar_meters), tr!(menu_bar_meters_note));
        setting_row(ui, title, note, theme, |ui| {
            for meter in Meter::ALL.into_iter().rev() {
                let shown = bar.meters.contains(&meter);
                let id = ui.scope_id().with(("menu_bar_meter", meter));
                let style = PillStyle::Subtle;
                if pill_button(ui, id, meter.label(), shown, style, theme).clicked() {
                    if shown && bar.meters.len() > 1 {
                        bar.meters.remove(&meter);
                    } else {
                        bar.meters.insert(meter);
                    }
                }
            }
        });
        ui.separator();
        let (title, note) = (tr!(menu_bar_interval), tr!(menu_bar_interval_note));
        setting_row(ui, title, note, theme, |ui| {
            ui.add(
                egui::DragValue::new(&mut bar.interval_ms)
                    .range(500..=30_000)
                    .speed(100)
                    .suffix(tr!(ms)),
            );
        });
        ui.separator();
        let title = tr!(menu_bar_window_at_start);
        let note = tr!(menu_bar_window_at_start_note);
        setting_row(ui, title, note, theme, |ui| {
            toggle_switch(ui, &mut bar.window_at_start, theme);
        });
    });
    *bar != before
}

fn render_general_section(
    ui: &mut Ui,
    settings: &mut AppSettings,
    theme: &Theme,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    #[cfg(feature = "diagnostics")]
    ui.collapsing(tr!(developer_timings), |ui| {
        use heft_application::diagnostics::{Operation, timings};
        ui.label(tr!(timing_scope));
        egui::Grid::new("timings").striped(true).show(ui, |ui| {
            for label in [
                tr!(timing_operation),
                tr!(timing_count),
                tr!(timing_median),
                tr!(timing_p95),
            ] {
                ui.strong(label);
            }
            ui.end_row();
            for timing in timings() {
                ui.label(match timing.operation {
                    Operation::Scan => tr!(timing_scan),
                    Operation::Audit => tr!(timing_audit),
                    Operation::TreeRebuild => tr!(timing_rebuild),
                    Operation::DesktopUi => tr!(timing_ui),
                });
                ui.monospace(timing.samples.to_string());
                for value in [timing.median, timing.p95] {
                    ui.monospace(format!("{:.2}", value.as_secs_f64() * 1000.));
                }
                ui.end_row();
            }
        });
    });
    card(ui, theme, |ui| {
        ui.label(
            RichText::new(tr!(appearance))
                .size(14.0)
                .strong()
                .color(theme.text),
        );
        ui.label(
            RichText::new(tr!(select_the_color_theme_across_surfaces_charts_and))
                .size(11.5)
                .color(theme.text_dim),
        );
        ui.add_space(8.0);

        ui.columns(3, |cols| {
            for (idx, tk) in ThemeKind::ALL.iter().enumerate() {
                let col_ui = &mut cols[idx % 3];
                let preview = theme_for(*tk);
                let active = settings.theme == *tk;
                let border = if active {
                    Stroke::new(1.8_f32, theme.accent)
                } else {
                    Stroke::new(1.0_f32, theme.stroke)
                };
                let frame_resp = egui::Frame::new()
                    .fill(preview.surface)
                    .stroke(border)
                    .corner_radius(cr(10.0))
                    .inner_margin(egui::Margin::same(10))
                    .show(col_ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tk.label())
                                    .size(12.5)
                                    .strong()
                                    .color(preview.text),
                            );
                            if active {
                                badge(
                                    ui,
                                    tr!(active),
                                    with_alpha(preview.accent, 0.28),
                                    preview.text,
                                );
                            }
                        });
                        ui.add_space(5.0);
                        ui.horizontal(|ui| {
                            for c in [
                                preview.bg_top,
                                preview.accent,
                                preview.accent2,
                                preview.ok,
                                preview.danger,
                            ] {
                                let (r, _) =
                                    ui.allocate_exact_size(Vec2::splat(13.0), egui::Sense::hover());
                                ui.painter().rect_filled(r, CornerRadius::same(4), c);
                            }
                        });
                    })
                    .response;
                if frame_resp.interact(egui::Sense::click()).clicked() {
                    settings.theme = *tk;
                    action = SettingsAction::ThemeSelected(*tk);
                }
                col_ui.add_space(6.0);
            }
        });
    });

    ui.add_space(10.0);

    if cfg!(target_os = "macos") {
        if render_menu_bar_card(ui, settings, theme) {
            action = SettingsAction::SettingsChanged;
        }
        ui.add_space(10.0);
    }

    card(ui, theme, |ui| {
        ui.label(
            RichText::new(tr!(workspace_safety))
                .size(14.0)
                .strong()
                .color(theme.text),
        );
        ui.add_space(4.0);
        ui.separator();

        setting_row(
            ui,
            tr!(default_landing_page),
            tr!(resource_view_opened_when_heft_launches_without_a),
            theme,
            |ui| {
                egui::ComboBox::from_id_salt("set_default_tab")
                    .selected_text(settings.default_tab.label())
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for rt in [
                            ResourceTab::Overview,
                            ResourceTab::Disk,
                            ResourceTab::Cpu,
                            ResourceTab::Memory,
                            ResourceTab::Lenses,
                        ] {
                            if ui
                                .selectable_label(settings.default_tab == rt, rt.label())
                                .clicked()
                            {
                                settings.default_tab = rt;
                                action = SettingsAction::SettingsChanged;
                            }
                        }
                    });
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(default_disk_view),
            tr!(primary_visualization_shown_inside_disk_and_change_mode),
            theme,
            |ui| {
                egui::ComboBox::from_id_salt("set_default_disk_view")
                    .selected_text(settings.default_disk_view.label())
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for m in DiskViewMode::ALL {
                            if ui
                                .selectable_label(settings.default_disk_view == m, m.label())
                                .clicked()
                            {
                                settings.default_disk_view = m;
                                action = SettingsAction::SettingsChanged;
                            }
                        }
                    });
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(show_inspector_panel_on_startup),
            tr!(display_contextual_node_metadata_and_multi_lens_rule),
            theme,
            |ui| {
                if toggle_switch(ui, &mut settings.show_inspector_on_startup, theme) {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(auto_save_multi_lens_rules),
            tr!(write_config_yaml_immediately_after_drag_and_drop),
            theme,
            |ui| {
                if toggle_switch(ui, &mut settings.auto_save_lens_rules, theme) {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(confirm_before_moving_to_trash),
            tr!(show_a_review_dialog_before_moving_staged_collector),
            theme,
            |ui| {
                if toggle_switch(ui, &mut settings.confirm_before_trash, theme) {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(allow_permanent_delete_in_collector),
            tr!(show_the_delete_permanently_action_protected_os_paths),
            theme,
            |ui| {
                if toggle_switch(ui, &mut settings.allow_permanent_delete, theme) {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
    });

    action
}

fn render_hosts_section(
    ui: &mut Ui,
    settings: &mut AppSettings,
    hosts_order: &[HostId],
    hosts: &HashMap<HostId, HostRuntimeState>,
    theme: &Theme,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    card(ui, theme, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr!(ssh_remote_hosts))
                    .size(14.0)
                    .strong()
                    .color(theme.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_pill_button(
                    ui,
                    ui.scope_id().with("set_add_ssh_popup_btn"),
                    IconKind::Plus,
                    tr!(add_ssh_host),
                    false,
                    PillStyle::Primary,
                    theme,
                )
                .clicked()
                {
                    action = SettingsAction::OpenAddSshModal;
                }
                if icon_pill_button(
                    ui,
                    ui.scope_id().with("set_rediscover_hosts"),
                    IconKind::Refresh,
                    tr!(reload_hosts),
                    false,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                {
                    action = SettingsAction::RediscoverHosts;
                }
            });
        });
        ui.separator();

        setting_row(
            ui,
            tr!(auto_discover_ssh_config),
            tr!(include_non_wildcard_ssh_host_entries_automatically_at),
            theme,
            |ui| {
                if toggle_switch(ui, &mut settings.auto_discover_ssh_config, theme) {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(auto_provision_remote_agent),
            tr!(upload_or_build_headless_heft_agent_automatically_when),
            theme,
            |ui| {
                if toggle_switch(ui, &mut settings.auto_provision_remote_agent, theme) {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
    });

    ui.add_space(10.0);

    card(ui, theme, |ui| {
        ui.label(
            RichText::new(tr!(configured_machines))
                .size(14.0)
                .strong()
                .color(theme.text),
        );
        ui.separator();

        ui.weak(tr!(host_visibility_hint));
        ui.weak(tr!(host_group_hint));
        let mut reported_names = std::collections::BTreeMap::new();
        for id in hosts_order {
            if let Some(host) = hosts.get(id)
                && host.profile.is_remote()
                && let Some(sample) = host.telemetry_history.latest()
            {
                let name = sample.host.hostname.trim();
                if !name.is_empty() && !name.eq_ignore_ascii_case("localhost") {
                    reported_names
                        .entry(name)
                        .or_insert_with(Vec::new)
                        .push(host.profile.label.as_str());
                }
            }
        }
        for (name, labels) in reported_names.iter().filter(|(_, labels)| labels.len() > 1) {
            ui.label(format!(tr!(matching_hostname_fmt), labels.join(", "), name));
        }
        for (idx, hid) in hosts_order.iter().enumerate() {
            let Some(h) = hosts.get(hid) else {
                continue;
            };
            if idx > 0 {
                ui.separator();
            }
            ui.horizontal(|ui| {
                let (icon_r, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                heft_ui::paint_icon(
                    ui.painter(),
                    icon_r,
                    if h.profile.is_remote() {
                        IconKind::HostRemote
                    } else {
                        IconKind::HostLocal
                    },
                    theme.accent,
                    1.5,
                );
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&h.profile.label)
                                .size(12.5)
                                .strong()
                                .color(theme.text),
                        );
                        let origin = if h.profile.id == HostId::LOCAL {
                            tr!(local)
                        } else if h.profile.from_ssh_config {
                            "~/.ssh/config"
                        } else {
                            tr!(custom_ssh)
                        };
                        badge(ui, origin, theme.surface_hi, theme.text_dim);
                    });
                    if let HostKind::Ssh {
                        target,
                        default_path,
                        ..
                    } = &h.profile.kind
                    {
                        ui.label(
                            RichText::new(format!(
                                tr!(default_path_fmt),
                                default_path = default_path,
                                target = target
                            ))
                            .size(11.0)
                            .color(theme.text_dim),
                        );
                        ui.horizontal(|ui| {
                            let mut group = settings
                                .host_groups
                                .get(hid.as_str())
                                .cloned()
                                .unwrap_or_default();
                            let label = ui.small(tr!(host_group));
                            let edit = ui
                                .add(
                                    egui::TextEdit::singleline(&mut group)
                                        .id(ui.scope_id().with(("host_group", hid)))
                                        .desired_width(120.0),
                                )
                                .labelled_by(label.id);
                            if !group.is_empty() && ui.small_button(tr!(clear)).clicked() {
                                group.clear();
                            } else if !edit.changed() {
                                return;
                            }
                            settings.set_host_group(hid, &group);
                            action = SettingsAction::SettingsChanged;
                        });
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let busy = h.scan.running()
                        || h.dupe_scanning
                        || matches!(h.agent_status, AgentStatus::Installing(_));
                    if h.profile.is_remote()
                        && ui
                            .add_enabled(!busy, egui::Button::new(tr!(hide_host)))
                            .clicked()
                    {
                        action = SettingsAction::SetHostVisible(hid.clone(), false);
                    }
                    if !busy
                        && h.profile.id != HostId::LOCAL
                        && !h.profile.from_ssh_config
                        && icon_button(
                            ui,
                            ui.scope_id().with(("set_del_host", hid)),
                            IconKind::Trash,
                            24.0,
                            false,
                            tr!(remove_ssh_host),
                            theme,
                        )
                        .clicked()
                    {
                        action = SettingsAction::RemoveCustomHost(hid.clone());
                    }
                    if h.profile.is_remote()
                        && pill_button(
                            ui,
                            ui.scope_id().with(("set_prov_host", hid)),
                            tr!(verify_agent),
                            false,
                            PillStyle::Subtle,
                            theme,
                        )
                        .clicked()
                    {
                        action = SettingsAction::ProvisionHost(hid.clone());
                    }
                    let (st_text, st_col) = match &h.agent_status {
                        AgentStatus::Ready(v) => (format!(tr!(ready_fmt), v = v), theme.ok),
                        AgentStatus::Installing(m) => (m.clone(), theme.warn),
                        AgentStatus::Fallback(_) => (tr!(posix_fallback).into(), theme.warn),
                        AgentStatus::Unknown => (tr!(idle).into(), theme.text_faint),
                    };
                    badge(ui, &st_text, with_alpha(st_col, 0.16), st_col);
                });
            });
        }
    });

    if !settings.hidden_hosts.is_empty() {
        ui.add_space(10.0);
        card(ui, theme, |ui| {
            ui.strong(tr!(hidden_hosts));
            for hid in &settings.hidden_hosts {
                ui.separator();
                ui.horizontal(|ui| {
                    let label = hosts
                        .get(hid)
                        .map_or(hid.as_str(), |h| h.profile.label.as_str());
                    ui.label(label);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr!(restore_host)).clicked() {
                            action = SettingsAction::SetHostVisible(hid.clone(), true);
                        }
                    });
                });
            }
        });
    }
    action
}

fn render_storage_section(
    ui: &mut Ui,
    settings: &mut AppSettings,
    theme: &Theme,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    card(ui, theme, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr!(storage_locations))
                    .size(14.0)
                    .strong()
                    .color(theme.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if pill_button(
                    ui,
                    ui.scope_id().with("apply_storage_paths_btn"),
                    tr!(apply_reload),
                    false,
                    PillStyle::Primary,
                    theme,
                )
                .clicked()
                {
                    action = SettingsAction::ReloadStoragePaths;
                }
            });
        });
        ui.separator();

        setting_row(
            ui,
            tr!(snapshots_directory),
            &format!(tr!(active_fmt), settings.resolved_snapshots_dir().display()),
            theme,
            |ui| {
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut settings.snapshots_dir)
                            .hint_text(tr!(default_os_data_folder))
                            .desired_width(270.0),
                    )
                    .changed()
                {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(multi_lens_yaml_path),
            &format!(tr!(active_fmt), settings.resolved_lenses_path().display()),
            theme,
            |ui| {
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut settings.lenses_config_path)
                            .hint_text(tr!(default_config_yaml))
                            .desired_width(270.0),
                    )
                    .changed()
                {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(custom_ssh_hosts_yaml_path),
            &format!(tr!(active_fmt), settings.resolved_hosts_path().display()),
            theme,
            |ui| {
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut settings.hosts_config_path)
                            .hint_text(tr!(default_hosts_yaml))
                            .desired_width(270.0),
                    )
                    .changed()
                {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(snapshot_compaction_cap),
            tr!(maximum_retained_disk_tree_nodes_per_saved_snapshot),
            theme,
            |ui| {
                if ui
                    .add(
                        egui::DragValue::new(&mut settings.snapshot_max_nodes)
                            .range(5_000..=300_000)
                            .speed(1_000),
                    )
                    .changed()
                {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(include_telemetry_history_in_snapshots),
            tr!(store_recent_cpu_and_memory_timeline_samples_alongside),
            theme,
            |ui| {
                if toggle_switch(ui, &mut settings.snapshot_include_history, theme) {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
    });

    card(ui, theme, |ui| {
        if archive_settings(ui, &mut settings.archive_destinations) {
            action = SettingsAction::SettingsChanged;
        }
    });
    action
}

fn archive_settings(
    ui: &mut Ui,
    destinations: &mut Vec<heft_config::destinations::Destination>,
) -> bool {
    use heft_config::destinations::Adapter;
    ui.strong(tr!(archive_destinations));
    ui.label(tr!(archive_hint));
    let mut changed = false;
    let mut remove = None;
    for index in 0..destinations.len() {
        ui.push_id(index, |ui| {
            let d = &mut destinations[index];
            ui.horizontal_wrapped(|ui| {
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut d.name)
                            .hint_text(tr!(name))
                            .desired_width(130.0),
                    )
                    .changed();
                changed |= ui
                    .selectable_value(&mut d.adapter, Adapter::Volume, tr!(archive_volume))
                    .changed();
                changed |= ui
                    .selectable_value(&mut d.adapter, Adapter::Rclone, tr!(archive_remote))
                    .changed();
                if ui.button(tr!(archive_remove)).clicked() {
                    remove = Some(index);
                }
            });
            let hint = match d.adapter {
                Adapter::Volume => tr!(archive_folder),
                Adapter::Rclone => tr!(archive_remote_folder),
            };
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut d.location)
                        .hint_text(hint)
                        .desired_width(f32::INFINITY),
                )
                .changed();
            if let Err(err) = d.validate() {
                ui.label(err.to_string());
            } else if heft_config::destinations::resolve(destinations, &destinations[index].name)
                .is_err()
            {
                ui.label(tr!(archive_duplicate));
            }
        });
    }
    if let Some(i) = remove {
        destinations.remove(i);
        changed = true;
    }
    if ui.button(tr!(archive_add)).clicked() {
        destinations.push(Default::default());
        changed = true;
    }
    changed
}

fn render_scanner_section(
    ui: &mut Ui,
    settings: &mut AppSettings,
    theme: &Theme,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    card(ui, theme, |ui| {
        ui.label(
            RichText::new(tr!(scanner_behavior))
                .size(14.0)
                .strong()
                .color(theme.text),
        );
        ui.separator();

        setting_row(
            ui,
            tr!(default_local_scan_path),
            tr!(initial_path_prefilled_for_the_local_machine_workspace),
            theme,
            |ui| {
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut settings.default_scan_path)
                            .desired_width(260.0),
                    )
                    .changed()
                {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(max_traversal_depth),
            tr!(maximum_directory_depth_indexed_during_full_disk_scans),
            theme,
            |ui| {
                if ui
                    .add(egui::DragValue::new(&mut settings.scan_max_depth).range(2..=128))
                    .changed()
                {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(include_hidden_files),
            tr!(index_dotfiles_and_dot_directories_such_as_cargo),
            theme,
            |ui| {
                if toggle_switch(ui, &mut settings.scan_include_hidden, theme) {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(stay_on_same_filesystem),
            tr!(avoid_descending_into_mounted_external_or_network_volumes),
            theme,
            |ui| {
                if toggle_switch(ui, &mut settings.scan_same_filesystem, theme) {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(skip_macos_cloudstorage_stubs),
            tr!(skip_icloud_drive_and_fileprovider_mount_directories),
            theme,
            |ui| {
                if toggle_switch(ui, &mut settings.skip_cloud_storage, theme) {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
    });

    ui.add_space(10.0);

    card(ui, theme, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr!(excluded_names))
                    .size(14.0)
                    .strong()
                    .color(theme.text),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_pill_button(
                    ui,
                    ui.scope_id().with("set_add_excl_popup"),
                    IconKind::Plus,
                    tr!(add_exclusion),
                    false,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                {
                    action = SettingsAction::OpenAddExclusionModal;
                }
            });
        });
        ui.separator();

        if settings.exclude_names.is_empty() {
            ui.label(
                RichText::new(tr!(no_folder_or_file_name_exclusions_configured))
                    .size(12.0)
                    .color(theme.text_dim),
            );
        } else {
            let mut rm_idx = None;
            ui.horizontal_wrapped(|ui| {
                for (idx, name) in settings.exclude_names.iter().enumerate() {
                    if ui.small_button(format!("{name} ×")).clicked() {
                        rm_idx = Some(idx);
                    }
                }
            });
            if let Some(idx) = rm_idx {
                settings.exclude_names.remove(idx);
                action = SettingsAction::SettingsChanged;
            }
        }
    });

    action
}

fn render_telemetry_section(
    ui: &mut Ui,
    settings: &mut AppSettings,
    theme: &Theme,
) -> SettingsAction {
    let mut action = SettingsAction::None;

    card(ui, theme, |ui| {
        ui.label(
            RichText::new(tr!(polling_alert_thresholds))
                .size(14.0)
                .strong()
                .color(theme.text),
        );
        ui.separator();

        setting_row(
            ui,
            tr!(local_telemetry_poll_interval),
            tr!(refresh_rate_in_milliseconds_for_local_machine_cpu),
            theme,
            |ui| {
                if ui
                    .add(
                        egui::DragValue::new(&mut settings.local_poll_interval_ms)
                            .range(500..=15_000)
                            .speed(100)
                            .suffix(tr!(ms)),
                    )
                    .changed()
                {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(remote_ssh_telemetry_poll_interval),
            tr!(refresh_rate_in_milliseconds_for_remote_hosts_over),
            theme,
            |ui| {
                if ui
                    .add(
                        egui::DragValue::new(&mut settings.remote_poll_interval_ms)
                            .range(1000..=60_000)
                            .speed(250)
                            .suffix(tr!(ms)),
                    )
                    .changed()
                {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(cpu_highlight_threshold),
            tr!(highlight_cpu_utilization_warnings_above_this_percentage),
            theme,
            |ui| {
                if ui
                    .add(
                        egui::DragValue::new(&mut settings.cpu_alert_threshold_pct)
                            .range(10.0..=100.0)
                            .speed(1.0)
                            .suffix("%"),
                    )
                    .changed()
                {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(memory_alert_threshold),
            tr!(highlight_memory_usage_warnings_above_this_percentage),
            theme,
            |ui| {
                if ui
                    .add(
                        egui::DragValue::new(&mut settings.mem_alert_threshold_pct)
                            .range(10.0..=100.0)
                            .speed(1.0)
                            .suffix("%"),
                    )
                    .changed()
                {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
        ui.separator();

        setting_row(
            ui,
            tr!(duplicate_scan_minimum_file_size),
            tr!(ignore_files_smaller_than_this_size_during_cleanup),
            theme,
            |ui| {
                if ui
                    .add(
                        egui::DragValue::new(&mut settings.default_dupe_min_size_kb)
                            .range(1..=1_048_576)
                            .speed(16)
                            .suffix(tr!(kib)),
                    )
                    .changed()
                {
                    action = SettingsAction::SettingsChanged;
                }
            },
        );
    });

    action
}

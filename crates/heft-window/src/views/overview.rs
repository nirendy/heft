use super::host_activity::{Module, navigate_modules, render_host_activity, render_module};
use crate::state::{HostRuntimeState, ResourceTab};
use egui::{self, RichText, Stroke, Ui, Vec2};
use heft_core::format::{format_bytes, format_pct};
use heft_core::resources::{HostInfo, NetworkSnapshot, TelemetrySnapshot};
use heft_core::snapshot::SnapshotMeta;
use heft_core::{HostId, Resource};
use heft_lenses::LensConfig;
use heft_remote::AgentStatus;
use heft_ui::meters::{MenuBarSettings, host_meters_button};
use heft_ui::tr;
use heft_ui::{
    IconKind, PillStyle, Theme, badge, capacity_meter, card, cr, icon_pill_button,
    paint_sparkline_area, pill_button, with_alpha,
};
use std::collections::HashMap;

pub enum OverviewAction {
    None,
    JumpTo { host_id: HostId, tab: ResourceTab },
    OpenHostChanges { host_id: HostId, tab: ResourceTab },
    StartScan { host_id: HostId, path: String },
    PollHost(HostId),
    RefreshAllHosts,
    OpenAddSshModal,
    OpenSaveSnapshotModal,
    ApplyView(String),
    MetersChanged,
}

pub struct OverviewInput<'a> {
    pub fleet: Option<&'a [HostId]>,
    pub hosts: &'a HashMap<HostId, HostRuntimeState>,
    pub active_host_id: &'a HostId,
    pub snapshots: &'a [SnapshotMeta],
    pub lens_cfg: &'a LensConfig,
}

pub fn render_overview(
    ui: &mut Ui,
    input: &OverviewInput<'_>,
    menu_bar: Option<&mut MenuBarSettings>,
    theme: &Theme,
) -> OverviewAction {
    let OverviewInput {
        fleet,
        hosts,
        active_host_id,
        snapshots,
        lens_cfg,
    } = *input;
    let hosts_order = fleet.unwrap_or_else(|| std::slice::from_ref(active_host_id));
    let dashboard = fleet.is_none();
    let mut action = OverviewAction::None;

    let mut total_vol_used: u64 = 0;
    let mut total_vol_cap: u64 = 0;
    let mut system_reclaimable: u64 = 0;
    let mut total_reclaimable: u64 = 0;
    let mut total_scanned_bytes: u64 = 0;
    let mut scanned_hosts: usize = 0;
    let mut cpu_sum: f32 = 0.0;
    let mut total_cores: usize = 0;
    let mut peak_cpu: f32 = -1.0;
    let mut peak_cpu_host = String::new();
    let mut total_mem_used: u64 = 0;
    let mut total_mem_cap: u64 = 0;
    let mut reporting_hosts: usize = 0;

    for hid in hosts_order {
        let Some(host) = hosts.get(hid) else {
            continue;
        };
        let reclaimable: u64 = host.scan.cleanables().iter().map(|c| c.bytes).sum();

        if let Some(tree) = host.scan.live_disk() {
            total_reclaimable = total_reclaimable.saturating_add(reclaimable);
            scanned_hosts += 1;
            total_scanned_bytes = total_scanned_bytes.saturating_add(tree.total_bytes());
        }
        if let Some(snap) = host.telemetry_history.latest() {
            reporting_hosts += 1;
            if let Some(vol) = snap.volume_for_path("/") {
                for finding in host.scan.cleanables() {
                    if snap
                        .volume_for_path(&finding.path)
                        .is_some_and(|v| v.mount_point == vol.mount_point)
                    {
                        system_reclaimable = system_reclaimable.saturating_add(finding.bytes);
                    }
                }
                total_vol_used = total_vol_used.saturating_add(vol.occupied_bytes());
                total_vol_cap = total_vol_cap.saturating_add(vol.total_bytes);
            }
            cpu_sum += snap.cpu.total_pct;
            total_cores += snap.host.core_count;
            if snap.cpu.total_pct > peak_cpu {
                peak_cpu = snap.cpu.total_pct;
                peak_cpu_host = host.profile.label.clone();
            }
            total_mem_used = total_mem_used.saturating_add(snap.memory.used_bytes);
            total_mem_cap = total_mem_cap.saturating_add(snap.memory.total_bytes);
        }
    }

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(
                hosts
                    .get(active_host_id)
                    .filter(|_| dashboard)
                    .map_or(tr!(overview), |host| &host.profile.label),
            )
            .size(20.0)
            .strong()
            .color(theme.text),
        );
        if dashboard {
            if let Some(host) = hosts.get(active_host_id) {
                host_badges(ui, host, snapshots, theme);
            }
        } else {
            badge(
                ui,
                &format!(tr!(host_s_live_fmt), hosts_order.len(), reporting_hosts),
                theme.surface_hi,
                theme.text_dim,
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !dashboard
                && icon_pill_button(
                    ui,
                    ui.scope_id().with("ov_add_ssh_btn"),
                    IconKind::Plus,
                    tr!(add_ssh_host),
                    false,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
            {
                action = OverviewAction::OpenAddSshModal;
            }
            if icon_pill_button(
                ui,
                ui.scope_id().with("ov_snapshot_btn"),
                IconKind::Snapshot,
                tr!(snapshot),
                false,
                PillStyle::Primary,
                theme,
            )
            .clicked()
            {
                action = OverviewAction::OpenSaveSnapshotModal;
            }
            if icon_pill_button(
                ui,
                ui.scope_id().with("ov_refresh_all_btn"),
                IconKind::Refresh,
                if dashboard {
                    tr!(refresh)
                } else {
                    tr!(refresh_all)
                },
                false,
                PillStyle::Subtle,
                theme,
            )
            .clicked()
            {
                action = if dashboard {
                    OverviewAction::PollHost(active_host_id.clone())
                } else {
                    OverviewAction::RefreshAllHosts
                };
            }
            if dashboard
                && let Some(meters) = menu_bar
                && meters.enabled
                && host_meters_button(ui, meters, active_host_id, theme)
            {
                action = OverviewAction::MetersChanged;
            }
        });
    });

    ui.add_space(10.0);

    let mut content;
    let ui = if dashboard {
        let body = ui.available_rect_before_wrap();
        let (module, area) = navigate_modules(ui, theme);
        content = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("host_activity_content")
                .max_rect(area),
        );
        ui.advance_cursor_after_rect(body);
        if module != Module::Dashboard
            && let Some(host) = hosts.get(active_host_id)
        {
            return render_module(&mut content, module, host, hosts, theme).unwrap_or(action);
        }
        &mut content
    } else {
        ui
    };

    egui::ScrollArea::vertical()
        .id_salt(("overview_fleet_scroll", dashboard.then_some(active_host_id)))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail_w = ui.available_width().max(320.0);
            let sum_w = ((avail_w - 20.0) / 3.0).max(190.0);

            if !dashboard {
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(sum_w, 128.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            card(ui, theme, |ui| {
                                ui.horizontal(|ui| {
                                    let (ir, _) = ui.allocate_exact_size(
                                        Vec2::splat(14.0),
                                        egui::Sense::hover(),
                                    );
                                    heft_ui::paint_icon(
                                        ui.painter(),
                                        ir,
                                        IconKind::Disk,
                                        theme.accent,
                                        1.45,
                                    );
                                    ui.label(
                                        RichText::new(tr!(fleet_storage))
                                            .size(13.5)
                                            .strong()
                                            .color(theme.text),
                                    );
                                });
                                ui.separator();
                                if total_vol_cap > 0 {
                                    capacity_meter(
                                        ui,
                                        total_vol_used,
                                        total_vol_cap,
                                        system_reclaimable,
                                        tr!(aggregate_volumes),
                                        theme,
                                    );
                                } else {
                                    ui.label(
                                        RichText::new(tr!(waiting_for_volume_telemetry))
                                            .size(11.5)
                                            .color(theme.text_dim),
                                    );
                                }
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(format!(
                                        tr!(scanned_host_reclaimable_fmt),
                                        format_bytes(total_scanned_bytes),
                                        if scanned_hosts == 1 { "" } else { "s" },
                                        format_bytes(total_reclaimable),
                                        scanned_hosts = scanned_hosts
                                    ))
                                    .size(11.0)
                                    .color(theme.text_dim),
                                );
                            });
                        },
                    );

                    ui.allocate_ui_with_layout(
                        Vec2::new(sum_w, 128.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            card(ui, theme, |ui| {
                                ui.horizontal(|ui| {
                                    let (ir, _) = ui.allocate_exact_size(
                                        Vec2::splat(14.0),
                                        egui::Sense::hover(),
                                    );
                                    heft_ui::paint_icon(
                                        ui.painter(),
                                        ir,
                                        IconKind::Cpu,
                                        theme.accent,
                                        1.45,
                                    );
                                    ui.label(
                                        RichText::new(tr!(fleet_cpu))
                                            .size(13.5)
                                            .strong()
                                            .color(theme.text),
                                    );
                                });
                                ui.separator();
                                let avg_cpu = if reporting_hosts > 0 {
                                    cpu_sum / reporting_hosts as f32
                                } else {
                                    0.0
                                };
                                ui.label(
                                    RichText::new(if reporting_hosts > 0 {
                                        format!(tr!(avg_fmt), format_pct(avg_cpu))
                                    } else {
                                        "—".into()
                                    })
                                    .size(20.0)
                                    .strong()
                                    .color(theme.accent),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(format!(
                                        tr!(total_cores_across_reporting_host_s_fmt),
                                        reporting_hosts = reporting_hosts,
                                        total_cores = total_cores
                                    ))
                                    .size(11.0)
                                    .color(theme.text_dim),
                                );
                                if !peak_cpu_host.is_empty() {
                                    ui.label(
                                        RichText::new(format!(
                                            tr!(peak_fmt),
                                            format_pct(peak_cpu),
                                            peak_cpu_host = peak_cpu_host
                                        ))
                                        .size(11.0)
                                        .color(theme.text_dim),
                                    );
                                }
                            });
                        },
                    );

                    ui.allocate_ui_with_layout(
                        Vec2::new(sum_w, 128.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            card(ui, theme, |ui| {
                                ui.horizontal(|ui| {
                                    let (ir, _) = ui.allocate_exact_size(
                                        Vec2::splat(14.0),
                                        egui::Sense::hover(),
                                    );
                                    heft_ui::paint_icon(
                                        ui.painter(),
                                        ir,
                                        IconKind::Memory,
                                        theme.accent2,
                                        1.45,
                                    );
                                    ui.label(
                                        RichText::new(tr!(fleet_memory_snapshots))
                                            .size(13.5)
                                            .strong()
                                            .color(theme.text),
                                    );
                                });
                                ui.separator();
                                if total_mem_cap > 0 {
                                    capacity_meter(
                                        ui,
                                        total_mem_used,
                                        total_mem_cap,
                                        0,
                                        tr!(aggregate_physical_ram),
                                        theme,
                                    );
                                } else {
                                    ui.label(
                                        RichText::new(tr!(waiting_for_memory_telemetry))
                                            .size(11.5)
                                            .color(theme.text_dim),
                                    );
                                }
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(format!(
                                        tr!(saved_snapshot_s_across_fleet_fmt),
                                        snapshots.len()
                                    ))
                                    .size(11.0)
                                    .color(theme.text_dim),
                                );
                            });
                        },
                    );
                });

                ui.add_space(12.0);
            }

            for hid in hosts_order {
                let Some(host) = hosts.get(hid) else {
                    continue;
                };
                let snap = host.telemetry_history.latest();
                let is_active_host = hid == active_host_id;
                let border_col = if is_active_host {
                    with_alpha(theme.accent, 0.55)
                } else {
                    theme.stroke
                };

                egui::Frame::new()
                    .fill(theme.surface)
                    .stroke(Stroke::new(1.0_f32, border_col))
                    .corner_radius(cr(10.0))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        if !dashboard {
                            ui.horizontal_wrapped(|ui| {
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                                heft_ui::paint_icon(
                                    ui.painter(),
                                    ir,
                                    if host.profile.is_remote() {
                                        IconKind::HostRemote
                                    } else {
                                        IconKind::HostLocal
                                    },
                                    theme.accent,
                                    1.5,
                                );
                                ui.label(
                                    RichText::new(&host.profile.label)
                                        .size(15.0)
                                        .strong()
                                        .color(theme.text),
                                );
                                host_badges(ui, host, snapshots, theme);

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if pill_button(
                                            ui,
                                            ui.scope_id().with(("ov_h_chg", hid)),
                                            tr!(changes),
                                            false,
                                            PillStyle::Ghost,
                                            theme,
                                        )
                                        .clicked()
                                        {
                                            action = OverviewAction::OpenHostChanges {
                                                host_id: hid.clone(),
                                                tab: ResourceTab::Disk,
                                            };
                                        }
                                        for tab in [ResourceTab::Disk, ResourceTab::HostDashboard] {
                                            let id = ui.scope_id().with(("ov_h", tab.label(), hid));
                                            let (label, style) = (tab.label(), PillStyle::Ghost);
                                            if pill_button(ui, id, label, false, style, theme)
                                                .clicked()
                                            {
                                                action = OverviewAction::JumpTo {
                                                    host_id: hid.clone(),
                                                    tab,
                                                };
                                            }
                                        }
                                        if host.profile.is_remote()
                                            && snap.is_none()
                                            && pill_button(
                                                ui,
                                                ui.scope_id().with(("ov_h_poll", hid)),
                                                tr!(connect_poll),
                                                false,
                                                PillStyle::Primary,
                                                theme,
                                            )
                                            .clicked()
                                        {
                                            action = OverviewAction::PollHost(hid.clone());
                                        }
                                    },
                                );
                            });

                            ui.separator();
                        }

                        let card_w = ((ui.available_width() - 30.0) / 4.0).max(150.0);
                        ui.horizontal_top(|ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(card_w, 98.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    let reclaimable: u64 =
                                        host.scan.cleanables().iter().map(|c| c.bytes).sum();
                                    if let Some(sample) = snap {
                                        let primary = host
                                            .scan
                                            .live_disk()
                                            .map_or("/", |tree| tree.root_path.as_str());
                                        volume_summary(ui, sample, primary, theme);
                                    }
                                    ui.add_space(4.0);
                                    if let Some(tree) = host.scan.live_disk() {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!(
                                                    tr!(scan_scope_fmt),
                                                    tree.root_path
                                                ))
                                                .small(),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(&tree.root_path);
                                        ui.label(
                                            RichText::new(format!(
                                                tr!(scanned_files_fmt),
                                                format_bytes(tree.total_bytes()),
                                                tree.total_files()
                                            ))
                                            .size(11.0)
                                            .color(theme.text_dim),
                                        );
                                        if reclaimable > 0 {
                                            ui.label(
                                                RichText::new(format!(
                                                    tr!(cleanables_items_fmt),
                                                    format_bytes(reclaimable),
                                                    host.scan.cleanables().len()
                                                ))
                                                .size(11.0)
                                                .color(theme.warn),
                                            );
                                        }
                                    } else {
                                        if pill_button(
                                            ui,
                                            ui.scope_id().with(("ov_h_scan", hid)),
                                            tr!(scan_default_path),
                                            false,
                                            PillStyle::Subtle,
                                            theme,
                                        )
                                        .on_hover_text(format!(
                                            tr!(scan_scope_fmt),
                                            host.profile.default_scan_path()
                                        ))
                                        .clicked()
                                        {
                                            action = OverviewAction::StartScan {
                                                host_id: hid.clone(),
                                                path: host.profile.default_scan_path(),
                                            };
                                        }
                                    }
                                },
                            );

                            ui.allocate_ui_with_layout(
                                Vec2::new(card_w, 98.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    let vals: Vec<f32> = host
                                        .telemetry_history
                                        .iter()
                                        .map(|s| s.cpu.total_pct)
                                        .collect();
                                    let cur_lbl = snap
                                        .map(|s| format_pct(s.cpu.total_pct))
                                        .unwrap_or_else(|| "—".into());
                                    let opened = paint_sparkline_area(
                                        ui,
                                        heft_ui::Sparkline {
                                            values: &vals,
                                            max_val: 100.0,
                                            line_color: theme.accent,
                                            title: tr!(cpu),
                                            current_label: &cur_lbl,
                                            scrubbed_idx: None,
                                            height: 64.0,
                                        },
                                        theme,
                                    );
                                    if opened.is_some() {
                                        action = OverviewAction::JumpTo {
                                            host_id: hid.clone(),
                                            tab: ResourceTab::Cpu,
                                        };
                                    }
                                },
                            );

                            ui.allocate_ui_with_layout(
                                Vec2::new(card_w, 98.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    let vals: Vec<f32> = host
                                        .telemetry_history
                                        .iter()
                                        .map(|s| s.memory.used_pct())
                                        .collect();
                                    let cur_lbl = snap
                                        .map(|s| {
                                            format!(
                                                "{} / {}",
                                                format_bytes(s.memory.used_bytes),
                                                format_bytes(s.memory.total_bytes)
                                            )
                                        })
                                        .unwrap_or_else(|| "—".into());
                                    let opened = paint_sparkline_area(
                                        ui,
                                        heft_ui::Sparkline {
                                            values: &vals,
                                            max_val: 100.0,
                                            line_color: theme.accent2,
                                            title: tr!(memory),
                                            current_label: &cur_lbl,
                                            scrubbed_idx: None,
                                            height: 64.0,
                                        },
                                        theme,
                                    );
                                    if opened.is_some() {
                                        action = OverviewAction::JumpTo {
                                            host_id: hid.clone(),
                                            tab: ResourceTab::Memory,
                                        };
                                    }
                                },
                            );
                            ui.allocate_ui_with_layout(
                                Vec2::new(card_w, 98.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    let rate = |s: &TelemetrySnapshot| {
                                        s.network.as_ref().map_or(0, NetworkSnapshot::per_sec)
                                    };
                                    let vals: Vec<f32> = host
                                        .telemetry_history
                                        .iter()
                                        .map(|s| rate(s) as f32)
                                        .collect();
                                    let now = snap.filter(|s| s.network.is_some()).map(rate);
                                    let cur_lbl = now.map_or_else(
                                        || "—".into(),
                                        |rate| Resource::Network.unit().format(rate),
                                    );
                                    let opened = paint_sparkline_area(
                                        ui,
                                        heft_ui::Sparkline {
                                            values: &vals,
                                            max_val: vals.iter().copied().fold(10_000.0, f32::max),
                                            line_color: theme.ok,
                                            title: tr!(network),
                                            current_label: &cur_lbl,
                                            scrubbed_idx: None,
                                            height: 64.0,
                                        },
                                        theme,
                                    );
                                    if opened.is_some() {
                                        action = OverviewAction::JumpTo {
                                            host_id: hid.clone(),
                                            tab: ResourceTab::Network,
                                        };
                                    }
                                },
                            );
                        });

                        if dashboard && let Some(sample) = snap {
                            render_host_activity(ui, &host.telemetry_history, sample, theme);
                        }

                        if let Some(s) = snap
                            && !s.processes.is_empty()
                        {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(tr!(top))
                                        .size(11.0)
                                        .strong()
                                        .color(theme.text_faint),
                                );
                                for p in s.processes.iter().take(4) {
                                    badge(
                                        ui,
                                        &format!(
                                            "{}  {:.1}% · {}",
                                            p.name,
                                            p.cpu_pct,
                                            format_bytes(p.effective_memory_bytes())
                                        ),
                                        theme.surface_hi,
                                        theme.text_dim,
                                    );
                                }
                            });
                        }
                    });

                ui.add_space(10.0);
            }

            card(ui, theme, |ui| {
                ui.label(
                    RichText::new(tr!(multi_lens_custom_routes))
                        .size(14.0)
                        .strong()
                        .color(theme.text),
                );
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    for view in &lens_cfg.views {
                        if pill_button(
                            ui,
                            ui.scope_id().with(("ov_view", &view.name)),
                            &view.name,
                            false,
                            PillStyle::Subtle,
                            theme,
                        )
                        .on_hover_text(view.route.arrange.join(" → "))
                        .clicked()
                        {
                            action = OverviewAction::ApplyView(view.name.clone());
                        }
                    }
                });
            });
        });

    action
}

pub(super) fn connection_badge(ui: &mut Ui, host: &HostRuntimeState, theme: &Theme) {
    let (label, color) = if host.profile.is_remote() {
        match &host.agent_status {
            AgentStatus::Ready(_) if host.telemetry_used_agent => (tr!(ssh_agent), theme.ok),
            AgentStatus::Ready(_) => (tr!(ssh_posix), theme.ok),
            AgentStatus::Installing(message) => (message.as_str(), theme.accent),
            AgentStatus::Fallback(_) => (tr!(ssh_posix), theme.warn),
            AgentStatus::Unknown => {
                badge(ui, tr!(not_polled), theme.surface_hi, theme.text_faint);
                return;
            }
        }
    } else {
        (tr!(local), theme.ok)
    };
    badge(ui, label, with_alpha(color, 0.20), color);
}

fn host_badges(ui: &mut Ui, host: &HostRuntimeState, snapshots: &[SnapshotMeta], theme: &Theme) {
    if let Some(sample) = host.telemetry_history.latest() {
        let HostInfo {
            hostname, os, arch, ..
        } = &sample.host;
        let about = format!(tr!(host_about_fmt), hostname, os, arch);
        badge(ui, &about, theme.surface_hi, theme.text_dim);
    }
    connection_badge(ui, host, theme);
    let saved = snapshots.iter().filter(|s| s.host_id == host.profile.id);
    let saved = saved.count();
    if saved > 0 {
        let label = format!(tr!(snap_fmt), host_snaps = saved);
        badge(ui, &label, theme.surface_hi, theme.text_dim);
    }
}

fn volume_summary(
    ui: &mut Ui,
    sample: &heft_core::resources::TelemetrySnapshot,
    path: &str,
    theme: &Theme,
) {
    let primary = sample.volume_for_path(path);
    let row = |ui: &mut Ui, volume: &heft_core::resources::DiskVolumeInfo| {
        let label = format!(
            tr!(volume_choice_fmt),
            volume.mount_point,
            format_bytes(volume.available_bytes),
            format_bytes(volume.total_bytes)
        );
        ui.add(egui::Label::new(RichText::new(&label).size(12.0)).truncate())
            .on_hover_text(label);
    };
    if let Some(volume) = primary {
        row(ui, volume);
        let fraction = volume.occupied_bytes() as f32 / volume.total_bytes.max(1) as f32;
        ui.add(
            egui::ProgressBar::new(fraction)
                .desired_height(6.0)
                .fill(theme.accent),
        );
    }
    let others = sample.volumes.len() - usize::from(primary.is_some());
    if others == 0 {
        return;
    }
    let title = if primary.is_some() {
        format!(tr!(other_volumes_fmt), others)
    } else {
        tr!(volumes).to_owned()
    };
    egui::CollapsingHeader::new(title)
        .id_salt(("mounts", &sample.host.id))
        .show(ui, |ui| {
            if sample.volumes.len() > 1 {
                ui.small(tr!(shared_space_note));
            }
            egui::ScrollArea::vertical()
                .max_height(150.0)
                .show(ui, |ui| {
                    for volume in &sample.volumes {
                        if !primary.is_some_and(|v| std::ptr::eq(v, volume)) {
                            row(ui, volume);
                        }
                    }
                });
        });
}

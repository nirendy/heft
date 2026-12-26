use heft_core::action::ProcessSignal;
use heft_ui::tr;
use heft_ui::visualization::{TreeRenderer, TreeView, address_key};
pub struct ProcessPanel<'a> {
    pub snap: &'a TelemetrySnapshot,
    pub history: &'a TelemetryHistory,
    pub engine: &'a LensEngine,
    pub lens_columns: &'a [String],
    pub resource: Resource,
    pub q: &'a str,
    pub compact_split: bool,
    pub is_secondary: bool,
}
use crate::process_rows::RowLayout;
use crate::state::{HostRuntimeState, PaneState, ProcessViewMode, rebuild_pane_process_tree};
use crate::views::process_table::{process_column_choice, render_process_table};
use chrono::{DateTime, Local, TimeZone};
use egui::{self, Key, RichText, Stroke, Ui, Vec2};
use heft_core::Resource;
use heft_core::format::{format_bytes, format_pct};
use heft_core::resources::{
    MemoryPressure, NetworkSnapshot, ProcessInfo, TelemetryHistory, TelemetrySnapshot,
};
use heft_core::safety::evaluate_process_safety;
use heft_core::tree::VirtualNodeKind;
use heft_lenses::LensEngine;
use heft_ui::{
    IconKind, PillStyle, Theme, badge, capacity_meter, card, cr, icon_pill_button, paint_core_grid,
    paint_sparkline_area, pill_button, with_alpha,
};
use std::collections::BTreeMap;
use std::sync::Arc;

const LEAST_NETWORK_SCALE: f32 = 10_000.0;

pub enum TelemetryAction {
    None,
    PollNow,
    RequestSignal {
        proc_info: ProcessInfo,
        signal: ProcessSignal,
    },
    EditMark {
        dimension: String,
        process: Box<ProcessInfo>,
        current: Option<String>,
        resource: Resource,
    },
    HideColumn {
        dimension: String,
        hidden: bool,
    },
    NewLens,
}

pub fn render_telemetry_view(
    ui: &mut Ui,
    pane: &mut PaneState,
    host: &HostRuntimeState,
    engine: &LensEngine,
    lens_columns: &[String],
    resource: Resource,
    theme: &Theme,
) -> TelemetryAction {
    let mut action = TelemetryAction::None;

    if host.telemetry_history.is_empty() {
        card(ui, theme, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr!(sampling_live_cpu_memory_telemetry));
                if pill_button(
                    ui,
                    ui.scope_id().with("poll_now_empty"),
                    tr!(poll_now),
                    false,
                    PillStyle::Primary,
                    theme,
                )
                .clicked()
                {
                    action = TelemetryAction::PollNow;
                }
            });
        });
        return action;
    }

    let samples: Vec<&TelemetrySnapshot> = host.telemetry_history.iter().collect();
    let pinned = pane.pinned_sample.clone();
    let snap = pinned.as_deref().unwrap_or(samples[samples.len() - 1]);
    let is_scrubbing = pinned.is_some();
    let pinned_idx = pinned.as_ref().and_then(|p| {
        samples
            .iter()
            .position(|s| s.timestamp_ms == p.timestamp_ms)
    });

    if is_scrubbing {
        let dt_str = Local
            .timestamp_millis_opt(snap.timestamp_ms)
            .single()
            .map(|d: DateTime<Local>| d.format(tr!(h_m_s)).to_string())
            .unwrap_or_else(|| tr!(past).into());
        egui::Frame::new()
            .fill(with_alpha(theme.warn, 0.18))
            .stroke(Stroke::new(1.0_f32, theme.warn))
            .corner_radius(cr(8.0))
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            tr!(inspecting_historical_snapshot_at_fmt),
                            dt_str = dt_str
                        ))
                        .strong()
                        .color(theme.warn),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if pill_button(
                            ui,
                            ui.scope_id().with("return_live_btn"),
                            tr!(return_to_live),
                            false,
                            PillStyle::Primary,
                            theme,
                        )
                        .clicked()
                        {
                            pane.pinned_sample = None;
                        }
                    });
                });
            });
        ui.add_space(6.0);
    }

    card(ui, theme, |ui| match resource {
        Resource::Network => {
            if let Some(clicked) = network_charts(ui, &samples, snap, pinned_idx, theme) {
                pane.pinned_sample = samples.get(clicked).map(|s| Arc::new((*s).clone()));
            }
        }
        Resource::Cpu => {
            let cpu_vals: Vec<f32> = samples.iter().map(|s| s.cpu.total_pct).collect();
            if let Some(clicked) = paint_sparkline_area(
                ui,
                heft_ui::Sparkline {
                    values: &cpu_vals,
                    max_val: 100.0,
                    line_color: theme.accent,
                    title: &format!(
                        tr!(cores_fmt),
                        snap.host.label, snap.host.cpu_brand, snap.host.core_count
                    ),
                    current_label: &format!(
                        tr!(load_fmt),
                        format_pct(snap.cpu.total_pct),
                        snap.cpu.load_avg[0],
                        snap.cpu.load_avg[1],
                        snap.cpu.load_avg[2]
                    ),
                    scrubbed_idx: pinned_idx,
                    height: 64.0,
                },
                theme,
            ) {
                pane.pinned_sample = samples.get(clicked).map(|s| Arc::new((*s).clone()));
            }
            ui.add_space(8.0);
            paint_core_grid(ui, &snap.cpu.per_core_pct, theme);
        }
        Resource::Disk | Resource::Memory => {
            let mem_vals: Vec<f32> = samples.iter().map(|s| s.memory.used_pct()).collect();
            if let Some(clicked) = paint_sparkline_area(
                ui,
                heft_ui::Sparkline {
                    values: &mem_vals,
                    max_val: 100.0,
                    line_color: theme.accent2,
                    title: &format!(tr!(memory_physical_footprint_fmt), snap.host.label),
                    current_label: &format!(
                        "{} / {} ({})",
                        format_bytes(snap.memory.used_bytes),
                        format_bytes(snap.memory.total_bytes),
                        format_pct(snap.memory.used_pct())
                    ),
                    scrubbed_idx: pinned_idx,
                    height: 64.0,
                },
                theme,
            ) {
                pane.pinned_sample = samples.get(clicked).map(|s| Arc::new((*s).clone()));
            }
            ui.add_space(8.0);
            capacity_meter(
                ui,
                snap.memory.used_bytes,
                snap.memory.total_bytes,
                0,
                tr!(physical_ram),
                theme,
            );
            ui.horizontal(|ui| {
                if snap.memory.swap_total > 0 {
                    ui.label(
                        RichText::new(format!(
                            tr!(swap_fmt),
                            format_bytes(snap.memory.swap_used),
                            format_bytes(snap.memory.swap_total)
                        ))
                        .size(12.0)
                        .color(theme.text_dim),
                    );
                }
                if let Some(pressure) = snap.memory.pressure {
                    let (label, col) = match pressure {
                        MemoryPressure::Normal => (tr!(pressure_normal), theme.ok),
                        MemoryPressure::Warning => (tr!(pressure_warning), theme.warn),
                        MemoryPressure::Critical => (tr!(pressure_critical), theme.danger),
                    };
                    badge(ui, label, with_alpha(col, 0.24), col);
                }
            });
        }
    });

    ui.add_space(8.0);

    ui.horizontal(|ui| {
        for (mode, label) in [
            (ProcessViewMode::FlatList, tr!(list)),
            (ProcessViewMode::ByApp, tr!(apps)),
            (ProcessViewMode::ProcessTree, tr!(tree)),
            (ProcessViewMode::ByLens, tr!(by_multi_lens)),
        ] {
            if pill_button(
                ui,
                ui.scope_id().with(("proc_mode", label)),
                label,
                pane.process_view_mode == mode,
                PillStyle::Subtle,
                theme,
            )
            .clicked()
            {
                pane.process_view_mode = mode;
            }
        }

        ui.separator();
        if icon_pill_button(
            ui,
            ui.scope_id().with("tel_inpage_split"),
            IconKind::Split,
            tr!(split),
            pane.telemetry_split_enabled,
            PillStyle::Subtle,
            theme,
        )
        .on_hover_text(tr!(compare_two_process_views_side_by_side_cmd))
        .clicked()
        {
            pane.toggle_telemetry_split();
        }
        if pane.telemetry_split_enabled {
            ui.label(RichText::new(tr!(vs)).size(11.0).color(theme.text_faint));
            for (mode, label) in [
                (ProcessViewMode::ByLens, tr!(lens)),
                (ProcessViewMode::ByApp, tr!(apps)),
                (ProcessViewMode::ProcessTree, tr!(tree)),
                (ProcessViewMode::FlatList, tr!(list)),
            ] {
                if pill_button(
                    ui,
                    ui.scope_id().with(("tel_split_sec", label)),
                    label,
                    pane.telemetry_split_secondary == mode,
                    PillStyle::Ghost,
                    theme,
                )
                .clicked()
                {
                    pane.telemetry_split_secondary = mode;
                }
            }
        }

        ui.separator();
        let search_resp = ui.add(
            egui::TextEdit::singleline(&mut pane.search_filter)
                .hint_text(tr!(search_processes_pid))
                .desired_width(180.0),
        );
        if pane.focus_search_requested {
            search_resp.request_focus();
            pane.focus_search_requested = false;
        }

        if pane.process_view_mode == ProcessViewMode::ByLens {
            ui.separator();
            if pill_button(
                ui,
                ui.scope_id().with("proc_viz_toggle"),
                if pane.proc_lens_use_treemap {
                    tr!(sunburst)
                } else {
                    tr!(treemap)
                },
                false,
                PillStyle::Ghost,
                theme,
            )
            .clicked()
            {
                pane.proc_lens_use_treemap = !pane.proc_lens_use_treemap;
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !host.telemetry_used_agent {
                badge(
                    ui,
                    tr!(posix_ssh_fallback),
                    with_alpha(theme.warn, 0.22),
                    theme.warn,
                );
            }
            if pill_button(
                ui,
                ui.scope_id().with("poll_now_btn"),
                tr!(refresh),
                false,
                PillStyle::Ghost,
                theme,
            )
            .clicked()
            {
                action = TelemetryAction::PollNow;
            }
            if let Some(chosen) = process_column_choice(ui, engine.config(), resource, lens_columns)
            {
                action = chosen;
            }
        });
    });

    ui.add_space(6.0);

    let q = pane.search_filter.trim().to_lowercase();

    if pane.telemetry_split_enabled {
        let avail = ui.available_size();
        let half_w = ((avail.x - 10.0) * 0.5).max(200.0);
        let content_h = avail.y.max(260.0);
        let primary_mode = pane.process_view_mode;
        let secondary_mode = pane.telemetry_split_secondary;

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
                            ui.push_id("tel_split_left", |ui| {
                                if let Some(act) = render_process_mode_panel(
                                    ui,
                                    primary_mode,
                                    pane,
                                    ProcessPanel {
                                        snap,
                                        history: &host.telemetry_history,
                                        engine,
                                        lens_columns,
                                        resource,
                                        q: &q,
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
                            ui.push_id("tel_split_right", |ui| {
                                if let Some(act) = render_process_mode_panel(
                                    ui,
                                    secondary_mode,
                                    pane,
                                    ProcessPanel {
                                        snap,
                                        history: &host.telemetry_history,
                                        engine,
                                        lens_columns,
                                        resource,
                                        q: &q,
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
        let mode = pane.process_view_mode;
        if let Some(act) = render_process_mode_panel(
            ui,
            mode,
            pane,
            ProcessPanel {
                snap,
                history: &host.telemetry_history,
                engine,
                lens_columns,
                resource,
                q: &q,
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

fn network_charts(
    ui: &mut Ui,
    samples: &[&TelemetrySnapshot],
    snap: &TelemetrySnapshot,
    scrubbed_idx: Option<usize>,
    theme: &Theme,
) -> Option<usize> {
    let Some(now) = snap.network else {
        ui.label(RichText::new(tr!(no_network_readings)).color(theme.text_dim));
        return None;
    };
    let unit = Resource::Network.unit();
    let mut clicked = None;
    let mut chart = |ui: &mut Ui, title: &str, pick: fn(&NetworkSnapshot) -> u64, color| {
        let rate = |s: &&TelemetrySnapshot| s.network.as_ref().map_or(0.0, |n| pick(n) as f32);
        let values: Vec<f32> = samples.iter().map(rate).collect();
        let peak = values.iter().copied().fold(LEAST_NETWORK_SCALE, f32::max);
        let chart = heft_ui::Sparkline {
            values: &values,
            max_val: peak,
            line_color: color,
            title,
            current_label: &unit.format(pick(&now)),
            scrubbed_idx,
            height: 64.0,
        };
        clicked = paint_sparkline_area(ui, chart, theme).or(clicked);
    };
    ui.columns(2, |cols| {
        chart(
            &mut cols[0],
            tr!(received),
            |n| n.received_per_sec,
            theme.ok,
        );
        chart(&mut cols[1], tr!(sent), |n| n.sent_per_sec, theme.accent);
    });
    let known: u64 = snap
        .processes
        .iter()
        .map(|p| Resource::Network.used_by(p))
        .sum();
    let totals = format!(
        tr!(network_totals_fmt),
        received = format_bytes(now.received_bytes),
        sent = format_bytes(now.sent_bytes),
        rest = unit.format(now.per_sec().saturating_sub(known))
    );
    ui.label(RichText::new(totals).size(12.0).color(theme.text_dim))
        .on_hover_text(tr!(network_unassigned_hint));
    clicked
}

fn render_process_mode_panel(
    ui: &mut Ui,
    mode: ProcessViewMode,
    pane: &mut PaneState,
    input: ProcessPanel<'_>,
    theme: &Theme,
) -> Option<TelemetryAction> {
    let layout = match mode {
        ProcessViewMode::ByLens => None,
        ProcessViewMode::FlatList => Some(RowLayout::List),
        ProcessViewMode::ByApp => Some(RowLayout::Apps),
        ProcessViewMode::ProcessTree => Some(RowLayout::Tree),
    };
    if let Some(layout) = layout {
        return render_process_table(ui, pane, layout, &input, theme);
    }
    let ProcessPanel {
        snap,
        engine,
        resource,
        q,
        compact_split,
        is_secondary,
        ..
    } = input;
    let mut action = None;

    {
        {
            let sample = Some(snap.timestamp_ms);
            if pane.proc_lens_tree.is_none() || pane.proc_lens_sample_ms != sample {
                rebuild_pane_process_tree(pane, &snap.processes, engine, resource);
                pane.proc_lens_sample_ms = sample;
            }
            if let Some(vtree) = pane.proc_lens_tree.clone() {
                let focus_vid = if pane.proc_lens_vid < vtree.nodes.len() {
                    pane.proc_lens_vid
                } else {
                    0
                };
                let avail = ui.available_size();
                if compact_split {
                    ui.allocate_ui_with_layout(
                        Vec2::new(avail.x, avail.y.max(260.0)),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            render_proc_lens_chart(
                                ui,
                                pane,
                                &vtree,
                                focus_vid,
                                is_secondary,
                                theme,
                            );
                        },
                    );
                } else {
                    let list_w = (avail.x * 0.42).clamp(280.0, 460.0);
                    let chart_w = (avail.x - list_w - 12.0).max(220.0);
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(chart_w, avail.y.max(260.0)),
                            egui::Layout::top_down(egui::Align::Center),
                            |ui| {
                                render_proc_lens_chart(
                                    ui,
                                    pane,
                                    &vtree,
                                    focus_vid,
                                    is_secondary,
                                    theme,
                                );
                            },
                        );

                        ui.allocate_ui_with_layout(
                            Vec2::new(list_w, avail.y.max(260.0)),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                card(ui, theme, |ui| {
                                    let cur = vtree.get(focus_vid);
                                    ui.horizontal(|ui| {
                                        if let Some(pvid) = cur.and_then(|n| n.parent)
                                            && ui.small_button(tr!(up_2)).clicked()
                                        {
                                            pane.set_proc_focus(pvid);
                                        }
                                        ui.label(
                                            RichText::new(cur.map_or(tr!(processes), |n| n.label.as_str()))
                                                .size(13.0)
                                                .strong()
                                                .color(theme.text),
                                        );
                                    });
                                    ui.separator();

                                    let kids: Vec<usize> = vtree
                                        .children_of(focus_vid)
                                        .iter()
                                        .copied()
                                        .filter(|&cid| {
                                            q.is_empty()
                                                || vtree
                                                    .get(cid)
                                                    .is_some_and(|n| n.label.to_lowercase().contains(q))
                                        })
                                        .collect();

                                    egui::ScrollArea::vertical()
                                        .id_salt(ui.scope_id().with("proc_lens_list"))
                                        .auto_shrink([false, false])
                                        .show_rows(ui, 28.0, kids.len(), |ui, range| {
                                            for idx in range {
                                                let cid = kids[idx];
                                                let node = &vtree.nodes[cid];
                                                ui.horizontal(|ui| {
                                                    let resp = ui.selectable_label(
                                                        matches!(node.kind, VirtualNodeKind::Process { pid } if pane.selected_pid == Some(pid)),
                                                        RichText::new(&node.label).size(12.0).color(theme.text),
                                                    );
                                                    if resp.clicked() {
                                                        if !node.children.is_empty() {
                                                            pane.set_proc_focus(cid);
                                                        } else if let VirtualNodeKind::Process { pid } = node.kind {
                                                            pane.selected_pid = Some(pid);
                                                        }
                                                    }
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                        |ui| {
                                                            if let VirtualNodeKind::Process { pid } = node.kind
                                                                && let Some(p) = snap.processes.iter().find(|p| p.pid == pid)
                                                                && !evaluate_process_safety(p).is_protected()
                                                                && ui.small_button(tr!(end)).clicked()
                                                            {
                                                                action = Some(TelemetryAction::RequestSignal {
                                                                    proc_info: p.clone(),
                                                                    signal: ProcessSignal::Terminate,
                                                                });
                                                            }
                                                            let val = vtree.unit.format(node.size);
                                                            ui.label(
                                                                RichText::new(val)
                                                                    .size(11.5)
                                                                    .color(theme.accent),
                                                            );
                                                        },
                                                    );
                                                });
                                            }
                                        });

                                    if !is_secondary && !ui.ctx().egui_wants_keyboard_input() && !kids.is_empty() {
                                        let cur_idx = pane
                                            .selected_pid
                                            .and_then(|pid| {
                                                kids.iter().position(|&cid| {
                                                    matches!(vtree.nodes[cid].kind, VirtualNodeKind::Process { pid: p } if p == pid)
                                                })
                                            })
                                            .unwrap_or(0);
                                        ui.input(|i| {
                                            if i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::J) {
                                                let next = (cur_idx + 1) % kids.len();
                                                let cid = kids[next];
                                                if let VirtualNodeKind::Process { pid } = vtree.nodes[cid].kind {
                                                    pane.selected_pid = Some(pid);
                                                } else {
                                                    pane.hovered_sunburst_key =
                                                        Some(address_key(&vtree.nodes[cid].address));
                                                }
                                            } else if i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::K) {
                                                let prev = cur_idx.checked_sub(1).unwrap_or(kids.len() - 1);
                                                let cid = kids[prev];
                                                if let VirtualNodeKind::Process { pid } = vtree.nodes[cid].kind {
                                                    pane.selected_pid = Some(pid);
                                                } else {
                                                    pane.hovered_sunburst_key =
                                                        Some(address_key(&vtree.nodes[cid].address));
                                                }
                                            } else if i.key_pressed(Key::Enter) || i.key_pressed(Key::ArrowRight) {
                                                let cid = kids[cur_idx];
                                                if !vtree.nodes[cid].children.is_empty() {
                                                    pane.set_proc_focus(cid);
                                                }
                                            } else if (i.key_pressed(Key::Backspace)
                                                || i.key_pressed(Key::ArrowLeft)
                                                || i.key_pressed(Key::Escape))
                                                && let Some(pvid) = vtree.get(focus_vid).and_then(|n| n.parent)
                                            {
                                                pane.set_proc_focus(pvid);
                                            }
                                        });
                                    }
                                });
                            },
                        );
                    });
                }
            }
        }
    }

    action
}

fn render_proc_lens_chart(
    ui: &mut Ui,
    pane: &mut PaneState,
    vtree: &heft_core::tree::VirtualTree,
    focus_vid: heft_core::tree::VirtualNodeId,
    is_secondary: bool,
    theme: &Theme,
) {
    let renderer = if pane.proc_lens_use_treemap {
        let anim = if is_secondary {
            &mut pane.split_proc_treemap_anim
        } else {
            &mut pane.proc_treemap_anim
        };
        TreeRenderer::Treemap(anim, &mut pane.treemap_focus_idx)
    } else {
        let anim = if is_secondary {
            &mut pane.split_proc_sunburst_anim
        } else {
            &mut pane.proc_sunburst_anim
        };
        TreeRenderer::Sunburst(anim, &mut pane.hovered_sunburst_key)
    };
    let inter = TreeView {
        vtree,
        tree_version: pane.proc_tree_version,
        focus_vid,
        selected_vid: None,
        free_bytes: 0,
        is_scanning: false,
        takes_keys: true,
    }
    .show(ui, renderer, theme);
    if inter.go_up
        && let Some(parent) = vtree.get(focus_vid).and_then(|n| n.parent)
    {
        pane.set_proc_focus(parent);
    } else if let Some(cid) = inter.clicked_vid {
        if !vtree.children_of(cid).is_empty() {
            pane.set_proc_focus(cid);
        } else if let Some(VirtualNodeKind::Process { pid }) = vtree.get(cid).map(|n| &n.kind) {
            pane.selected_pid = Some(*pid);
        }
    }
}

pub fn render_telemetry_cleanup_view(
    ui: &mut Ui,
    pane: &mut PaneState,
    host: &HostRuntimeState,
    resource: Resource,
    theme: &Theme,
) -> TelemetryAction {
    let mut action = TelemetryAction::None;

    let Some(snap) = host.telemetry_history.latest() else {
        card(ui, theme, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr!(sampling_live_processes));
                if pill_button(
                    ui,
                    ui.scope_id().with("tel_clean_poll"),
                    tr!(poll_now),
                    false,
                    PillStyle::Primary,
                    theme,
                )
                .clicked()
                {
                    action = TelemetryAction::PollNow;
                }
            });
        });
        return action;
    };

    let q = pane.search_filter.trim().to_lowercase();
    let mut consumers: Vec<&ProcessInfo> = snap
        .processes
        .iter()
        .filter(|p| resource != Resource::Network || resource.used_by(p) > 0)
        .filter(|p| !pane.hide_protected_processes || !evaluate_process_safety(p).is_protected())
        .filter(|p| {
            q.is_empty()
                || p.name.to_lowercase().contains(&q)
                || p.pid.to_string().contains(&q)
                || p.exe
                    .as_deref()
                    .is_some_and(|e| e.to_lowercase().contains(&q))
        })
        .collect();

    consumers.sort_by_key(|p| std::cmp::Reverse(resource.used_by(p)));
    let total = consumers.iter().map(|p| resource.used_by(p)).sum();

    card(ui, theme, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    tr!(manageable_processes_fmt),
                    count = consumers.len(),
                    total = resource.unit().format(total),
                    resource = resource.label()
                ))
                .size(13.0)
                .strong()
                .color(theme.accent),
            );
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut pane.search_filter)
                    .hint_text(tr!(filter_processes))
                    .desired_width(180.0),
            );
            ui.checkbox(
                &mut pane.hide_protected_processes,
                tr!(hide_protected_system_processes),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_pill_button(
                    ui,
                    ui.scope_id().with("tel_clean_refresh"),
                    IconKind::Refresh,
                    tr!(refresh),
                    false,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                {
                    action = TelemetryAction::PollNow;
                }
            });
        });
    });

    ui.add_space(6.0);

    let mut groups: BTreeMap<&str, Vec<&ProcessInfo>> = BTreeMap::new();
    for p in &consumers {
        groups.entry(p.name.as_str()).or_default().push(p);
    }
    let mut ranked_apps: Vec<(&str, Vec<&ProcessInfo>, u64)> = groups
        .into_iter()
        .filter(|(_, list)| list.len() > 1)
        .map(|(name, list)| {
            let used = list.iter().map(|p| resource.used_by(p)).sum();
            (name, list, used)
        })
        .collect();
    ranked_apps.sort_by_key(|app| std::cmp::Reverse(app.2));

    if !ranked_apps.is_empty() {
        card(ui, theme, |ui| {
            ui.label(
                RichText::new(tr!(apps_summary_multi_process_groups))
                    .size(13.0)
                    .strong()
                    .color(theme.text),
            );
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("tel_cleanup_apps_scroll")
                .max_height(170.0)
                .show(ui, |ui| {
                    for (name, list, used) in ranked_apps.into_iter().take(40) {
                        egui::CollapsingHeader::new(format!(
                            tr!(app_processes_fmt),
                            name = name,
                            count = list.len(),
                            used = resource.unit().format(used)
                        ))
                        .id_salt(("cleanup_app_grp", name))
                        .show(ui, |ui| {
                            for p in list {
                                if let Some(act) = render_cleanup_proc_row(ui, pane, p, theme) {
                                    action = act;
                                }
                            }
                        });
                    }
                });
        });
        ui.add_space(6.0);
    }

    card(ui, theme, |ui| {
        ui.label(
            RichText::new(format!(tr!(top_consumers_fmt), resource = resource.label()))
                .size(13.0)
                .strong()
                .color(theme.text),
        );
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("tel_cleanup_list_scroll")
            .auto_shrink([false, false])
            .show_rows(ui, 30.0, consumers.len(), |ui, range| {
                for idx in range {
                    if let Some(act) = render_cleanup_proc_row(ui, pane, consumers[idx], theme) {
                        action = act;
                    }
                }
            });
    });

    action
}

fn render_cleanup_proc_row(
    ui: &mut Ui,
    pane: &mut PaneState,
    p: &ProcessInfo,
    theme: &Theme,
) -> Option<TelemetryAction> {
    let mut action = None;
    let safety = evaluate_process_safety(p);
    let used = Resource::OF_PROCESSES
        .into_iter()
        .filter(|of| *of != Resource::Network || p.network.is_some())
        .map(|of| format!("{} {}", of.label(), of.unit().format(of.used_by(p))))
        .collect::<Vec<_>>()
        .join(" · ");
    let selected = pane.selected_pid == Some(p.pid);

    ui.horizontal(|ui| {
        if ui
            .selectable_label(
                selected,
                RichText::new(format!("{:>6}  {}", p.pid, p.name))
                    .size(12.0)
                    .color(theme.text),
            )
            .clicked()
        {
            pane.selected_pid = Some(p.pid);
        }

        if safety.is_protected() {
            badge(
                ui,
                tr!(protected),
                with_alpha(theme.danger, 0.22),
                theme.danger,
            );
        } else if safety.is_caution() {
            badge(ui, tr!(caution), with_alpha(theme.warn, 0.22), theme.warn);
        } else {
            badge(ui, tr!(safe), with_alpha(theme.ok, 0.18), theme.ok);
        }

        if let Some(ref exe) = p.exe {
            ui.label(RichText::new(exe).size(10.5).color(theme.text_faint));
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !safety.is_protected() {
                if pill_button(
                    ui,
                    ui.scope_id().with(("tel_clean_kill", p.pid)),
                    tr!(force_kill),
                    false,
                    PillStyle::Danger,
                    theme,
                )
                .clicked()
                {
                    action = Some(TelemetryAction::RequestSignal {
                        proc_info: p.clone(),
                        signal: ProcessSignal::Kill,
                    });
                }
                if pill_button(
                    ui,
                    ui.scope_id().with(("tel_clean_term", p.pid)),
                    tr!(terminate),
                    false,
                    PillStyle::Subtle,
                    theme,
                )
                .clicked()
                {
                    action = Some(TelemetryAction::RequestSignal {
                        proc_info: p.clone(),
                        signal: ProcessSignal::Terminate,
                    });
                }
            }
            ui.label(
                RichText::new(used)
                    .monospace()
                    .size(11.5)
                    .color(theme.text_dim),
            );
        });
    });

    action
}

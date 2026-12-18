use heft_core::action::ProcessSignal;
use heft_ui::tr;
pub struct ProcessPanel<'a> {
    pub snap: &'a TelemetrySnapshot,
    pub proc_by_pid: &'a HashMap<u32, &'a ProcessInfo>,
    pub engine: &'a LensEngine,
    pub metric: ProcessMetric,
    pub is_cpu: bool,
    pub is_scrubbing: bool,
    pub q: &'a str,
    pub compact_split: bool,
    pub is_secondary: bool,
}
use crate::state::{
    HostRuntimeState, PaneState, ProcessSort, ProcessViewMode, ResourceTab,
    rebuild_pane_process_tree,
};
use chrono::{DateTime, Local, TimeZone};
use egui::{self, Key, RichText, Stroke, Ui, Vec2};
use heft_core::format::{format_bytes, format_pct};
use heft_core::resources::{MemoryPressure, ProcessInfo, TelemetrySnapshot};
use heft_core::safety::evaluate_process_safety;
use heft_core::tree::VirtualNodeKind;
use heft_lenses::{LensEngine, ProcessMetric};
use heft_ui::{
    IconKind, PillStyle, Theme, badge, capacity_meter, card, cr, icon_pill_button, paint_core_grid,
    paint_sparkline_area, paint_sunburst, paint_treemap, pill_button, with_alpha,
};
use std::collections::{BTreeMap, HashMap};

pub enum TelemetryAction {
    None,
    PollNow,
    RequestSignal {
        proc_info: ProcessInfo,
        signal: ProcessSignal,
    },
}

pub fn render_telemetry_view(
    ui: &mut Ui,
    pane: &mut PaneState,
    host: &HostRuntimeState,
    engine: &LensEngine,
    theme: &Theme,
) -> TelemetryAction {
    let mut action = TelemetryAction::None;
    let is_cpu = pane.resource_tab == ResourceTab::Cpu;
    let metric = if is_cpu {
        ProcessMetric::Cpu
    } else {
        ProcessMetric::Memory
    };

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
    let active_idx = pane
        .scrubbed_sample_idx
        .filter(|&idx| idx < samples.len())
        .unwrap_or(samples.len() - 1);
    let snap = samples[active_idx];
    let is_scrubbing = pane.scrubbed_sample_idx.is_some();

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
                            pane.scrubbed_sample_idx = None;
                        }
                    });
                });
            });
        ui.add_space(6.0);
    }

    card(ui, theme, |ui| {
        if is_cpu {
            let cpu_vals: Vec<f32> = samples.iter().map(|s| s.cpu.total_pct).collect();
            if let Some(clicked) = paint_sparkline_area(
                ui,
                heft_ui::charts::Sparkline {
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
                    scrubbed_idx: pane.scrubbed_sample_idx,
                    height: 110.0,
                },
                theme,
            ) {
                pane.scrubbed_sample_idx = Some(clicked);
            }
            ui.add_space(8.0);
            paint_core_grid(ui, &snap.cpu.per_core_pct, theme);
        } else {
            let mem_vals: Vec<f32> = samples.iter().map(|s| s.memory.used_pct()).collect();
            if let Some(clicked) = paint_sparkline_area(
                ui,
                heft_ui::charts::Sparkline {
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
                    scrubbed_idx: pane.scrubbed_sample_idx,
                    height: 110.0,
                },
                theme,
            ) {
                pane.scrubbed_sample_idx = Some(clicked);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                capacity_meter(
                    ui,
                    snap.memory.used_bytes,
                    snap.memory.total_bytes,
                    0,
                    tr!(physical_ram),
                    theme,
                );
            });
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
            (ProcessViewMode::ByLens, tr!(by_multi_lens)),
            (ProcessViewMode::ByApp, tr!(by_app)),
            (ProcessViewMode::ProcessTree, tr!(process_tree)),
            (ProcessViewMode::FlatList, tr!(flat_list)),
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
        });
    });

    ui.add_space(6.0);

    let q = pane.search_filter.trim().to_lowercase();
    let proc_by_pid: HashMap<u32, &ProcessInfo> =
        snap.processes.iter().map(|p| (p.pid, p)).collect();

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
                                        proc_by_pid: &proc_by_pid,
                                        engine,
                                        metric,
                                        is_cpu,
                                        is_scrubbing,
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
                                        proc_by_pid: &proc_by_pid,
                                        engine,
                                        metric,
                                        is_cpu,
                                        is_scrubbing,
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
                proc_by_pid: &proc_by_pid,
                engine,
                metric,
                is_cpu,
                is_scrubbing,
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

fn render_process_mode_panel(
    ui: &mut Ui,
    mode: ProcessViewMode,
    pane: &mut PaneState,
    input: ProcessPanel<'_>,
    theme: &Theme,
) -> Option<TelemetryAction> {
    let ProcessPanel {
        snap,
        proc_by_pid,
        engine,
        metric,
        is_cpu,
        is_scrubbing,
        q,
        compact_split,
        is_secondary,
    } = input;
    let mut action = None;

    match mode {
        ProcessViewMode::ByLens => {
            if pane.proc_lens_tree.is_none() || is_scrubbing {
                rebuild_pane_process_tree(pane, &snap.processes, engine, metric);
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
                                            pane.proc_lens_vid = pvid;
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
                                                            pane.proc_lens_vid = cid;
                                                        } else if let VirtualNodeKind::Process { pid } = node.kind {
                                                            pane.selected_pid = Some(pid);
                                                        }
                                                    }
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                        |ui| {
                                                            if let VirtualNodeKind::Process { pid } = node.kind
                                                                && let Some(&p) = proc_by_pid.get(&pid)
                                                                && !evaluate_process_safety(p).is_protected()
                                                                && ui.small_button(tr!(end)).clicked()
                                                            {
                                                                action = Some(TelemetryAction::RequestSignal {
                                                                    proc_info: p.clone(),
                                                                    signal: ProcessSignal::Terminate,
                                                                });
                                                            }
                                                            let val = if is_cpu {
                                                                format!(tr!(cpu_fmt_6), node.size as f64 / 100.0)
                                                            } else {
                                                                format_bytes(node.size)
                                                            };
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
                                                        Some(heft_ui::address_key(&vtree.nodes[cid].address));
                                                }
                                            } else if i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::K) {
                                                let prev = cur_idx.checked_sub(1).unwrap_or(kids.len() - 1);
                                                let cid = kids[prev];
                                                if let VirtualNodeKind::Process { pid } = vtree.nodes[cid].kind {
                                                    pane.selected_pid = Some(pid);
                                                } else {
                                                    pane.hovered_sunburst_key =
                                                        Some(heft_ui::address_key(&vtree.nodes[cid].address));
                                                }
                                            } else if i.key_pressed(Key::Enter) || i.key_pressed(Key::ArrowRight) {
                                                let cid = kids[cur_idx];
                                                if !vtree.nodes[cid].children.is_empty() {
                                                    pane.proc_lens_vid = cid;
                                                }
                                            } else if (i.key_pressed(Key::Backspace)
                                                || i.key_pressed(Key::ArrowLeft)
                                                || i.key_pressed(Key::Escape))
                                                && let Some(pvid) = vtree.get(focus_vid).and_then(|n| n.parent)
                                            {
                                                pane.proc_lens_vid = pvid;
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
        ProcessViewMode::ByApp => {
            let mut groups: BTreeMap<&str, Vec<&ProcessInfo>> = BTreeMap::new();
            for p in &snap.processes {
                if !q.is_empty()
                    && !p.name.to_lowercase().contains(q)
                    && !p.pid.to_string().contains(q)
                {
                    continue;
                }
                groups.entry(p.name.as_str()).or_default().push(p);
            }
            let mut ranked: Vec<(&str, Vec<&ProcessInfo>, f32, u64)> = groups
                .into_iter()
                .map(|(name, list)| {
                    let cpu: f32 = list.iter().map(|p| p.cpu_pct).sum();
                    let mem: u64 = list.iter().map(|p| p.effective_memory_bytes()).sum();
                    (name, list, cpu, mem)
                })
                .collect();
            if is_cpu {
                ranked.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
            } else {
                ranked.sort_by_key(|b| std::cmp::Reverse(b.3));
            }

            card(ui, theme, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(ui.scope_id().with("proc_by_app"))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (name, list, cpu, mem) in ranked.into_iter().take(120) {
                            egui::CollapsingHeader::new(format!(
                                tr!(cpu_fmt_7),
                                list.len(),
                                cpu,
                                format_bytes(mem),
                                name = name
                            ))
                            .id_salt(("app_grp", name))
                            .show(ui, |ui| {
                                for p in list {
                                    if let Some(act) =
                                        render_process_row(ui, pane, p, engine, metric, theme)
                                    {
                                        action = Some(act);
                                    }
                                }
                            });
                        }
                    });
            });
        }
        ProcessViewMode::ProcessTree => {
            let mut children_map: HashMap<u32, Vec<&ProcessInfo>> = HashMap::new();
            let mut roots: Vec<&ProcessInfo> = Vec::new();
            let pids: std::collections::HashSet<u32> =
                snap.processes.iter().map(|p| p.pid).collect();
            for p in &snap.processes {
                if let Some(ppid) = p.ppid
                    && ppid != p.pid
                    && pids.contains(&ppid)
                {
                    children_map.entry(ppid).or_default().push(p);
                } else {
                    roots.push(p);
                }
            }

            fn flatten_tree<'a>(
                p: &'a ProcessInfo,
                depth: usize,
                children_map: &HashMap<u32, Vec<&'a ProcessInfo>>,
                out: &mut Vec<(usize, &'a ProcessInfo)>,
            ) {
                out.push((depth, p));
                if let Some(kids) = children_map.get(&p.pid) {
                    for k in kids {
                        flatten_tree(k, depth + 1, children_map, out);
                    }
                }
            }

            let mut flat = Vec::with_capacity(snap.processes.len());
            for r in roots {
                flatten_tree(r, 0, &children_map, &mut flat);
            }
            if !q.is_empty() {
                flat.retain(|(_, p)| {
                    p.name.to_lowercase().contains(q) || p.pid.to_string().contains(q)
                });
            }

            if !is_secondary && !ui.ctx().egui_wants_keyboard_input() && !flat.is_empty() {
                let cur_idx = pane
                    .selected_pid
                    .and_then(|pid| flat.iter().position(|(_, p)| p.pid == pid))
                    .unwrap_or(0);
                ui.input(|i| {
                    if i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::J) {
                        pane.selected_pid = Some(flat[(cur_idx + 1).min(flat.len() - 1)].1.pid);
                    } else if i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::K) {
                        pane.selected_pid = Some(flat[cur_idx.saturating_sub(1)].1.pid);
                    }
                });
            }

            card(ui, theme, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(ui.scope_id().with("proc_tree"))
                    .auto_shrink([false, false])
                    .show_rows(ui, 26.0, flat.len(), |ui, range| {
                        for idx in range {
                            let (depth, p) = flat[idx];
                            ui.horizontal(|ui| {
                                if depth > 0 {
                                    ui.add_space((depth.min(8) * 14) as f32);
                                    ui.label(RichText::new("└─").color(theme.text_faint));
                                }
                                if let Some(act) =
                                    render_process_row(ui, pane, p, engine, metric, theme)
                                {
                                    action = Some(act);
                                }
                            });
                        }
                    });
            });
        }
        ProcessViewMode::FlatList => {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr!(sort)).size(11.5).color(theme.text_dim));
                for (s, lbl) in [
                    (ProcessSort::CpuDesc, tr!(cpu_2)),
                    (ProcessSort::MemoryDesc, tr!(memory)),
                    (ProcessSort::PidAsc, tr!(pid)),
                    (ProcessSort::NameAsc, tr!(name)),
                ] {
                    if ui.selectable_label(pane.process_sort == s, lbl).clicked() {
                        pane.process_sort = s;
                    }
                }
            });

            let mut rows: Vec<&ProcessInfo> = snap
                .processes
                .iter()
                .filter(|p| {
                    q.is_empty()
                        || p.name.to_lowercase().contains(q)
                        || p.pid.to_string().contains(q)
                })
                .collect();
            match pane.process_sort {
                ProcessSort::CpuDesc => rows.sort_by(|a, b| {
                    b.cpu_pct
                        .partial_cmp(&a.cpu_pct)
                        .unwrap_or(std::cmp::Ordering::Equal)
                }),
                ProcessSort::MemoryDesc => {
                    rows.sort_by_key(|b| std::cmp::Reverse(b.effective_memory_bytes()));
                }
                ProcessSort::PidAsc => rows.sort_by_key(|p| p.pid),
                ProcessSort::NameAsc => rows.sort_by(|a, b| a.name.cmp(&b.name)),
            }

            if !is_secondary && !ui.ctx().egui_wants_keyboard_input() && !rows.is_empty() {
                let cur_idx = pane
                    .selected_pid
                    .and_then(|pid| rows.iter().position(|p| p.pid == pid))
                    .unwrap_or(0);
                ui.input(|i| {
                    if i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::J) {
                        pane.selected_pid = Some(rows[(cur_idx + 1).min(rows.len() - 1)].pid);
                    } else if i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::K) {
                        pane.selected_pid = Some(rows[cur_idx.saturating_sub(1)].pid);
                    }
                });
            }

            card(ui, theme, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(ui.scope_id().with("proc_flat"))
                    .auto_shrink([false, false])
                    .show_rows(ui, 26.0, rows.len(), |ui, range| {
                        for idx in range {
                            if let Some(act) =
                                render_process_row(ui, pane, rows[idx], engine, metric, theme)
                            {
                                action = Some(act);
                            }
                        }
                    });
            });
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
    if pane.proc_lens_use_treemap {
        let anim = if is_secondary {
            &mut pane.split_proc_treemap_anim
        } else {
            &mut pane.proc_treemap_anim
        };
        let inter = paint_treemap(
            ui,
            heft_ui::sunburst::TreeView {
                vtree,
                tree_version: pane.proc_tree_version,
                focus_vid,
                selected_vid: None,
                free_bytes: 0,
                is_scanning: false,
            },
            anim,
            pane.treemap_focus_idx,
            theme,
        );
        pane.treemap_focus_idx = inter.focus_idx;
        if inter.go_up
            && let Some(parent) = vtree.get(focus_vid).and_then(|n| n.parent)
        {
            pane.proc_lens_vid = parent;
        } else if let Some(cid) = inter.clicked_vid {
            if !vtree.children_of(cid).is_empty() {
                pane.proc_lens_vid = cid;
            } else if let Some(VirtualNodeKind::Process { pid }) = vtree.get(cid).map(|n| &n.kind) {
                pane.selected_pid = Some(*pid);
            }
        }
    } else {
        let anim = if is_secondary {
            &mut pane.split_proc_sunburst_anim
        } else {
            &mut pane.proc_sunburst_anim
        };
        let inter = paint_sunburst(
            ui,
            heft_ui::sunburst::TreeView {
                vtree,
                tree_version: pane.proc_tree_version,
                focus_vid,
                selected_vid: None,
                free_bytes: 0,
                is_scanning: false,
            },
            anim,
            pane.hovered_sunburst_key,
            theme,
        );
        pane.hovered_sunburst_key = inter.hovered_key;
        if inter.go_up
            && let Some(parent) = vtree.get(focus_vid).and_then(|n| n.parent)
        {
            pane.proc_lens_vid = parent;
        } else if let Some(cid) = inter.clicked_vid {
            if !vtree.children_of(cid).is_empty() {
                pane.proc_lens_vid = cid;
            } else if let Some(VirtualNodeKind::Process { pid }) = vtree.get(cid).map(|n| &n.kind) {
                pane.selected_pid = Some(*pid);
            }
        }
    }
}

pub fn render_telemetry_cleanup_view(
    ui: &mut Ui,
    pane: &mut PaneState,
    host: &HostRuntimeState,
    is_cpu: bool,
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

    if is_cpu {
        consumers.sort_by(|a, b| {
            b.cpu_pct
                .partial_cmp(&a.cpu_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    } else {
        consumers.sort_by_key(|p| std::cmp::Reverse(p.effective_memory_bytes()));
    }

    let total_cpu: f32 = consumers.iter().map(|p| p.cpu_pct).sum();
    let total_mem: u64 = consumers.iter().map(|p| p.effective_memory_bytes()).sum();

    card(ui, theme, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(if is_cpu {
                    format!(
                        tr!(manageable_processes_combined_cpu_fmt),
                        consumers.len(),
                        total_cpu
                    )
                } else {
                    format!(
                        tr!(manageable_processes_reclaimable_footprint_fmt),
                        consumers.len(),
                        format_bytes(total_mem)
                    )
                })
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
    let mut ranked_apps: Vec<(&str, Vec<&ProcessInfo>, f32, u64)> = groups
        .into_iter()
        .filter(|(_, list)| list.len() > 1)
        .map(|(name, list)| {
            let cpu: f32 = list.iter().map(|p| p.cpu_pct).sum();
            let mem: u64 = list.iter().map(|p| p.effective_memory_bytes()).sum();
            (name, list, cpu, mem)
        })
        .collect();
    if is_cpu {
        ranked_apps.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    } else {
        ranked_apps.sort_by_key(|b| std::cmp::Reverse(b.3));
    }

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
                    for (name, list, cpu, mem) in ranked_apps.into_iter().take(40) {
                        egui::CollapsingHeader::new(format!(
                            tr!(procs_cpu_fmt),
                            list.len(),
                            cpu,
                            format_bytes(mem),
                            name = name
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
            RichText::new(if is_cpu {
                tr!(top_cpu_consumers)
            } else {
                tr!(top_memory_consumers)
            })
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
                RichText::new(format!(
                    tr!(cpu_fmt_8),
                    p.cpu_pct,
                    format_bytes(p.effective_memory_bytes())
                ))
                .monospace()
                .size(11.5)
                .color(theme.text_dim),
            );
        });
    });

    action
}

fn render_process_row(
    ui: &mut Ui,
    pane: &mut PaneState,
    p: &ProcessInfo,
    engine: &LensEngine,
    metric: ProcessMetric,
    theme: &Theme,
) -> Option<TelemetryAction> {
    let mut action = None;
    let is_selected = pane.selected_pid == Some(p.pid);
    let safety = evaluate_process_safety(p);

    ui.horizontal(|ui| {
        let resp = ui.selectable_label(
            is_selected,
            RichText::new(format!("{:>6}  {}", p.pid, p.name))
                .size(12.0)
                .color(theme.text),
        );
        if resp.clicked() {
            pane.selected_pid = Some(p.pid);
        }

        let marks = engine.classify_process(p, metric);
        for dim in ["Tool", "Project"] {
            if let Some(m) = marks.get(dim) {
                let col = theme.key_color(m, 0);
                badge(ui, m, with_alpha(col, 0.24), theme.text);
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if safety.is_protected() {
                badge(
                    ui,
                    tr!(protected),
                    with_alpha(theme.danger, 0.22),
                    theme.danger,
                );
            } else {
                if ui
                    .small_button(tr!(kill))
                    .on_hover_text(format!(
                        tr!(force_kill_signal),
                        signal = ProcessSignal::Kill.symbol()
                    ))
                    .clicked()
                {
                    action = Some(TelemetryAction::RequestSignal {
                        proc_info: p.clone(),
                        signal: ProcessSignal::Kill,
                    });
                }
                if ui
                    .small_button(tr!(end))
                    .on_hover_text(format!(
                        tr!(terminate_signal),
                        signal = ProcessSignal::Terminate.symbol()
                    ))
                    .clicked()
                {
                    action = Some(TelemetryAction::RequestSignal {
                        proc_info: p.clone(),
                        signal: ProcessSignal::Terminate,
                    });
                }
            }

            let mem_lbl = if p.footprint_bytes.is_some() {
                format!(tr!(fp_fmt), format_bytes(p.effective_memory_bytes()))
            } else {
                format_bytes(p.effective_memory_bytes())
            };
            ui.label(
                RichText::new(format!(tr!(cpu_fmt_8), p.cpu_pct, mem_lbl))
                    .size(11.5)
                    .color(theme.text_dim),
            );
        });
    });

    action
}

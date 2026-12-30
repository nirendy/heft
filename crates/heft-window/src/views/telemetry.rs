use crate::activity_bar::ShownUse;
use crate::process_rows::{RowKey, RowLayout};
use crate::state::{HostRuntimeState, PaneState, ProcessViewMode, ViewPanel};
use crate::views::process_table::{
    process_column_choice, render_process_table, signal_request, step_selection,
};
use egui::{self, Key, RichText, Ui, Vec2};
use heft_core::Resource;
use heft_core::action::ProcessSignal;
use heft_core::resources::{ProcessInfo, TelemetryHistory};
use heft_core::safety::evaluate_process_safety;
use heft_core::tree::{VirtualNodeKind, VirtualTree};
use heft_lenses::LensEngine;
use heft_ui::tr;
use heft_ui::visualization::{TreeInteraction, TreeRenderer, TreeView, Unused};
use heft_ui::{
    IconKind, PillStyle, Theme, badge, card, card_title, card_title_font, icon_pill_button,
    pill_button, pill_choice, with_alpha, with_shortcut,
};
use std::collections::BTreeMap;

const LOWEST_CHART: f32 = 200.0;

const VIEW_MODES: [(ProcessViewMode, &str); 4] = [
    (ProcessViewMode::FlatList, tr!(list)),
    (ProcessViewMode::ByApp, tr!(apps)),
    (ProcessViewMode::ProcessTree, tr!(tree)),
    (ProcessViewMode::ByLens, tr!(by_multi_lens)),
];

pub struct ProcessPanel<'a> {
    pub show_unused: bool,
    pub shown: &'a ShownUse,
    pub history: &'a TelemetryHistory,
    pub engine: &'a LensEngine,
    pub lens_columns: &'a [String],
    pub resource: Resource,
    pub compact_split: bool,
    pub slot: usize,
}

pub enum TelemetryAction {
    ShowUnused(Resource, bool),
    None,
    PollNow,
    RequestSignal {
        proc_info: ProcessInfo,
        signal: ProcessSignal,
    },
    EditMark {
        dimension: String,
        pattern: String,
        current: Option<String>,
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
    show_unused: bool,
    theme: &Theme,
) -> TelemetryAction {
    let mut action = TelemetryAction::None;

    if host.telemetry_history.is_empty() {
        if super::readings::waiting_for_readings(ui, host, theme) {
            action = TelemetryAction::PollNow;
        }
        return action;
    }

    let Some(resource) = pane.resource_tab.process_resource() else {
        return action;
    };
    let Some(shown) = pane.shown_use.clone() else {
        return action;
    };

    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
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
            let columns = process_column_choice(ui, engine.config(), resource, lens_columns, theme);
            if let Some(chosen) = columns {
                action = chosen;
            }
            let wrapped = egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true);
            ui.with_layout(wrapped, |ui| {
                let modes = VIEW_MODES.map(|(mode, label)| (mode, None, label));
                let mode = &mut pane.process_view_mode;
                pill_choice(ui, mode, modes, PillStyle::Subtle, theme);

                ui.add_space(8.0);
                if icon_pill_button(
                    ui,
                    ui.scope_id().with("tel_inpage_split"),
                    IconKind::Split,
                    tr!(split),
                    pane.telemetry_split_enabled,
                    PillStyle::Subtle,
                    theme,
                )
                .on_hover_text(with_shortcut(
                    ui,
                    tr!(compare_two_process_views),
                    Key::Backslash,
                ))
                .clicked()
                {
                    pane.toggle_telemetry_split();
                }
                if pane.telemetry_split_enabled {
                    ui.label(RichText::new(tr!(vs)).size(11.0).color(theme.text_faint));
                    let second = &mut pane.telemetry_split_secondary;
                    let label = VIEW_MODES.iter().find(|(mode, _)| mode == second);
                    egui::ComboBox::from_id_salt("tel_split_sec")
                        .selected_text(label.map_or("", |(_, label)| *label))
                        .show_ui(ui, |ui| {
                            for (mode, label) in VIEW_MODES {
                                ui.selectable_value(second, mode, label);
                            }
                        });
                }

                ui.add_space(8.0);
                let search_resp = ui.add(
                    egui::TextEdit::singleline(&mut pane.search_filter)
                        .hint_text(tr!(search_processes_pid))
                        .desired_width(180.0),
                );
                let search_resp = search_resp.on_hover_text(tr!(process_filter_help));
                if let Some(name) = &pane.process_group
                    && ui.small_button(format!("{name} ×")).clicked()
                {
                    pane.go_up_processes();
                }
                if pane.focus_search_requested {
                    search_resp.request_focus();
                    pane.focus_search_requested = false;
                }

                if pane.shows_groups() {
                    ui.add_space(8.0);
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
                if !host.telemetry_used_agent {
                    badge(
                        ui,
                        tr!(posix_ssh_fallback),
                        with_alpha(theme.warn, 0.22),
                        theme.warn,
                    );
                }
            });
        });
    });

    let split = pane.telemetry_split_enabled;
    let modes = [pane.process_view_mode, pane.telemetry_split_secondary];
    let panel = |slot: usize| match modes[slot] {
        ProcessViewMode::ByLens => ViewPanel::ProcessChart(slot),
        _ => ViewPanel::ProcessTable(slot),
    };
    if !split && pane.shows_groups() {
        pane.focus_visible(ViewPanel::ProcessGroups, Some(panel(0)));
    } else {
        pane.focus_visible(panel(0), split.then(|| panel(1)));
    }
    let mut show_panel = |ui: &mut Ui, slot: usize| {
        let mode = modes[slot];
        let input = ProcessPanel {
            show_unused,
            shown: &shown,
            history: &host.telemetry_history,
            engine,
            lens_columns,
            resource,
            compact_split: split,
            slot,
        };
        let panel = |ui: &mut Ui| render_process_mode_panel(ui, mode, pane, input, theme);
        if let Some(act) = ui.push_id(("tel_split", slot), panel).inner {
            action = act;
        }
    };
    if split {
        ui.columns(2, |columns| {
            show_panel(&mut columns[0], 0);
            show_panel(&mut columns[1], 1);
        });
    } else {
        show_panel(ui, 0);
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
    let layout = match mode {
        ProcessViewMode::ByLens => None,
        ProcessViewMode::FlatList => Some(RowLayout::List),
        ProcessViewMode::ByApp => Some(RowLayout::Apps),
        ProcessViewMode::ProcessTree => Some(RowLayout::Tree),
    };
    if let Some(layout) = layout {
        return render_process_table(ui, pane, layout, &input, theme);
    }
    let (tree, shares) = pane.process_tree(
        input.shown,
        input.engine,
        input.resource,
        input.lens_columns,
    );
    let focus = pane.process_root(&tree);
    let selected = pane.selected_process_node(&tree);
    let unused = if pane.route.filters.is_empty()
        && pane.search_filter.trim().is_empty()
        && pane.process_group.is_none()
    {
        unused_capacity(input.shown, input.resource)
    } else {
        Unused::Hidden
    };
    let mut show_unused = input.show_unused;
    let mut chart = |ui: &mut Ui, pane: &mut PaneState| {
        let takes_keys = pane.panel_takes_keys(ui, ViewPanel::ProcessChart(input.slot));
        unused.toggle(ui, &mut show_unused, theme);
        let picture = TreeView {
            vtree: &tree,
            tree_version: pane.proc_tree_version,
            focus_vid: focus,
            can_go_up: pane.can_go_up_processes(),
            selected_vid: selected,
            unused: if show_unused { unused } else { Unused::Hidden },
            is_scanning: false,
            takes_keys,
            change_shares: shares.as_deref(),
        };
        let renderer = if pane.proc_lens_use_treemap {
            TreeRenderer::Treemap(&mut pane.proc_treemap_anim[input.slot])
        } else {
            TreeRenderer::Sunburst(&mut pane.proc_sunburst_anim[input.slot], None)
        };
        picture.show(ui, renderer, theme)
    };
    let avail = ui.available_size().max(Vec2::new(0.0, LOWEST_CHART));
    let layout = egui::Layout::top_down(egui::Align::Center);
    let mut action = None;
    let interaction = if input.compact_split {
        ui.allocate_ui_with_layout(avail, layout, |ui| chart(ui, pane))
            .inner
    } else {
        let width = (avail.x - ui.spacing().item_spacing.x).max(0.0);
        let list_w = (width * 0.42).clamp(280.0, 460.0).min(width * 0.5);
        ui.horizontal_top(|ui| {
            let mut interaction = ui
                .allocate_ui_with_layout(Vec2::new(width - list_w, avail.y), layout, |ui| {
                    chart(ui, pane)
                })
                .inner;
            ui.allocate_ui_with_layout(
                Vec2::new(list_w, avail.y),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    let listens = pane.panel_takes_keys(ui, ViewPanel::ProcessGroups);
                    let kids = tree.children_of(focus);
                    if listens {
                        group_keys(ui, kids, selected, &mut interaction);
                    }
                    card(ui, theme, |ui| {
                        ui.horizontal(|ui| {
                            if pane.can_go_up_processes() && ui.small_button(tr!(up_2)).clicked() {
                                interaction.go_up = true;
                            }
                            card_title(ui, &tree.nodes[focus].label, theme);
                        });
                        ui.separator();
                        egui::ScrollArea::vertical()
                            .id_salt(ui.scope_id().with("proc_lens_list"))
                            .auto_shrink([false, false])
                            .show_rows(ui, 28.0, kids.len(), |ui, range| {
                                for &id in &kids[range] {
                                    ui.horizontal(|ui| {
                                        let node = &tree.nodes[id];
                                        let label =
                                            RichText::new(&node.label).size(12.0).color(theme.text);
                                        if ui
                                            .selectable_label(selected == Some(id), label)
                                            .clicked()
                                        {
                                            interaction.clicked_vid = Some(id);
                                        }
                                        if let Some(chosen) =
                                            process_amount(ui, &tree, id, input.shown, theme)
                                        {
                                            action = Some(chosen);
                                        }
                                    });
                                }
                            });
                    });
                },
            );
            interaction
        })
        .inner
    };
    if interaction.go_up {
        pane.go_up_processes();
    } else if let Some(id) = interaction.clicked_vid {
        pane.open_process_node(&tree, id, input.engine.config());
    } else if let Some(id) = interaction.focused_vid {
        pane.select_process_node(&tree.nodes[id]);
    }
    if show_unused != input.show_unused {
        return Some(TelemetryAction::ShowUnused(input.resource, show_unused));
    }
    action
}

fn group_keys(ui: &Ui, kids: &[usize], selected: Option<usize>, interaction: &mut TreeInteraction) {
    let pressed = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
    let index = selected.and_then(|id| kids.iter().position(|&kid| kid == id));
    if pressed(Key::ArrowLeft) || pressed(Key::Backspace) || pressed(Key::Escape) {
        interaction.go_up = true;
    } else if pressed(Key::ArrowRight) || pressed(Key::Enter) {
        interaction.clicked_vid = kids.get(index.unwrap_or(0)).copied();
    } else if let Some(next) = step_selection(ui, index, kids.len()) {
        interaction.focused_vid = Some(kids[next]);
    }
}

fn process_amount(
    ui: &mut Ui,
    tree: &VirtualTree,
    id: usize,
    shown: &ShownUse,
    theme: &Theme,
) -> Option<TelemetryAction> {
    let node = &tree.nodes[id];
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let mut action = None;
        if let VirtualNodeKind::Process { pid } = node.kind
            && !shown.is_past()
            && let Some(p) = shown.sample.processes.iter().find(|p| p.pid == pid)
            && !evaluate_process_safety(p).is_protected()
            && ui.small_button(tr!(end)).clicked()
        {
            action = Some(signal_request(p, ProcessSignal::Terminate));
        }
        let val = tree.unit.format(node.size);
        ui.label(RichText::new(val).size(11.5).color(theme.accent));
        action
    })
    .inner
}

fn unused_capacity(shown: &ShownUse, resource: Resource) -> Unused {
    let sample = &shown.sample;
    if shown.is_past() {
        return Unused::Hidden;
    }
    match resource {
        Resource::Cpu if sample.host.core_count > 0 && sample.cpu.total_pct.is_finite() => {
            Unused::Cpu {
                idle_pct_hundredths: 10_000u64
                    .saturating_sub(heft_core::Load::of_machine(sample).of(resource)),
                cores: sample.host.core_count as u64,
            }
        }
        Resource::Memory if sample.memory.total_bytes > 0 => {
            Unused::Memory(sample.memory.available_bytes)
        }
        _ => Unused::Hidden,
    }
}

const ROOMY_WIDTH: f32 = 800.0;
const NARROWEST_PATH: f32 = 40.0;

pub fn render_telemetry_cleanup_view(
    ui: &mut Ui,
    pane: &mut PaneState,
    host: &HostRuntimeState,
    resource: Resource,
    theme: &Theme,
) -> TelemetryAction {
    let mut action = TelemetryAction::None;

    let Some(snap) = host.telemetry_history.latest() else {
        if super::readings::waiting_for_readings(ui, host, theme) {
            action = TelemetryAction::PollNow;
        }
        return action;
    };

    let search = crate::process_rows::ProcessSearch::new(pane.search_filter.trim());
    let mut consumers: Vec<&ProcessInfo> = snap
        .processes
        .iter()
        .filter(|p| resource != Resource::Network || resource.used_by(p) > 0)
        .filter(|p| !pane.hide_protected_processes || !evaluate_process_safety(p).is_protected())
        .filter(|p| search.includes(p))
        .collect();

    consumers.sort_by_key(|p| std::cmp::Reverse(resource.used_by(p)));
    let total = consumers.iter().map(|p| resource.used_by(p)).sum();

    card(ui, theme, |ui| {
        let has_room = ui.available_width() >= ROOMY_WIDTH;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let id = ui.scope_id().with("tel_clean_refresh");
                let (label, style) = (tr!(refresh), PillStyle::Subtle);
                if icon_pill_button(ui, id, IconKind::Refresh, label, false, style, theme).clicked()
                {
                    action = TelemetryAction::PollNow;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let summary = format!(
                        tr!(manageable_processes_fmt),
                        count = consumers.len(),
                        total = resource.unit().format(total),
                        resource = resource.label()
                    );
                    let summary = RichText::new(summary).font(card_title_font());
                    ui.add(egui::Label::new(summary.color(theme.accent)).truncate());
                    if has_room {
                        ui.separator();
                        render_cleanup_filters(ui, pane);
                    }
                });
            });
        });
        if !has_room {
            ui.horizontal_wrapped(|ui| render_cleanup_filters(ui, pane));
        }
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
            card_title(ui, tr!(apps_summary_multi_process_groups), theme);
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
                                if let Some(act) =
                                    render_cleanup_proc_row(ui, pane, p, resource, theme)
                                {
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
        let title = format!(tr!(top_consumers_fmt), resource = resource.label());
        card_title(ui, &title, theme);
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("tel_cleanup_list_scroll")
            .auto_shrink([false, false])
            .show_rows(ui, 30.0, consumers.len(), |ui, range| {
                for idx in range {
                    if let Some(act) =
                        render_cleanup_proc_row(ui, pane, consumers[idx], resource, theme)
                    {
                        action = act;
                    }
                }
            });
    });

    action
}

fn render_cleanup_filters(ui: &mut Ui, pane: &mut PaneState) {
    let filter = egui::TextEdit::singleline(&mut pane.search_filter);
    ui.add(filter.hint_text(tr!(filter_processes)).desired_width(180.0));
    ui.checkbox(
        &mut pane.hide_protected_processes,
        tr!(hide_protected_system_processes),
    );
}

fn render_cleanup_proc_row(
    ui: &mut Ui,
    pane: &mut PaneState,
    p: &ProcessInfo,
    resource: Resource,
    theme: &Theme,
) -> Option<TelemetryAction> {
    let mut action = None;
    let safety = evaluate_process_safety(p);
    let has_room = ui.available_width() >= ROOMY_WIDTH;
    let used = Resource::OF_PROCESSES
        .into_iter()
        .filter(|of| *of == resource || has_room)
        .filter(|of| *of != Resource::Network || p.network.is_some())
        .map(|of| format!("{} {}", of.label(), of.unit().format(of.used_by(p))))
        .collect::<Vec<_>>()
        .join(" · ");
    let selected = pane.selected_pid() == Some(p.pid);

    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !safety.is_protected() {
                for (label, signal, style) in [
                    (tr!(force_kill), ProcessSignal::Kill, PillStyle::Danger),
                    (tr!(terminate), ProcessSignal::Terminate, PillStyle::Subtle),
                ] {
                    let id = ui.scope_id().with(("cleanup_signal", p.pid, label));
                    if pill_button(ui, id, label, false, style, theme).clicked() {
                        action = Some(signal_request(p, signal));
                    }
                }
            }
            let used = RichText::new(used).monospace().size(11.5);
            ui.label(used.color(theme.text_dim));

            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if safety.is_protected() {
                    let fill = with_alpha(theme.danger, 0.22);
                    badge(ui, tr!(protected), fill, theme.danger);
                } else if safety.is_caution() {
                    badge(ui, tr!(caution), with_alpha(theme.warn, 0.22), theme.warn);
                }
                let name = RichText::new(format!("{:>6}  {}", p.pid, p.name)).size(12.0);
                let name = egui::Button::selectable(selected, name.color(theme.text));
                if ui.add(name.truncate()).clicked() {
                    pane.selected_row = Some(RowKey::Process(p.pid));
                }
                if let Some(exe) = p.exe.as_deref()
                    && ui.available_width() >= NARROWEST_PATH
                {
                    let path = RichText::new(exe).size(10.5).color(theme.text_faint);
                    ui.add(egui::Label::new(path).truncate());
                }
            });
        });
    });

    action
}

use super::layout::View;
use heft_core::action::ProcessSignal;
use heft_ui::tr;
use heft_ui::visualization::{TreeRenderer, TreeView, Unused};
pub struct ProcessPanel<'a> {
    pub show_unused: bool,
    pub shown: &'a ShownUse,
    pub history: &'a TelemetryHistory,
    pub engine: &'a LensEngine,
    pub lens_columns: &'a [String],
    pub resource: Resource,
    pub compact_split: bool,
    pub is_secondary: bool,
}
use crate::activity_bar::ShownUse;
use crate::process_rows::RowLayout;
use crate::state::{HostRuntimeState, PaneState, rebuild_pane_process_tree};
use crate::views::process_table::{process_column_choice, render_process_table, signal_request};
use egui::{self, RichText, Ui};
use heft_core::Resource;
use heft_core::resources::{ProcessInfo, TelemetryHistory};
use heft_core::safety::evaluate_process_safety;
use heft_core::tree::VirtualNodeKind;
use heft_lenses::LensEngine;
use heft_ui::{
    IconKind, PillStyle, Theme, badge, card, card_title, card_title_font, icon_pill_button,
    pill_button, with_alpha,
};
use std::collections::BTreeMap;

pub enum TelemetryAction {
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
                let search_resp = ui.add(
                    egui::TextEdit::singleline(&mut pane.search_filter)
                        .hint_text(tr!(search_processes_pid))
                        .desired_width(180.0),
                );
                let search_resp = search_resp.on_hover_text(tr!(process_filter_help));
                if pane.focus_search_requested {
                    search_resp.request_focus();
                    pane.focus_search_requested = false;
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

    let mut views = std::mem::take(pane.views(resource));
    let split = views.multiple();
    views.panels(ui, theme, |ui, mode, first| {
        let is_secondary = !first;
        let input = ProcessPanel {
            show_unused,
            shown: &shown,
            history: &host.telemetry_history,
            engine,
            lens_columns,
            resource,
            compact_split: split,
            is_secondary,
        };
        if let Some(act) = render_process_mode_panel(ui, mode, pane, input, theme) {
            action = act;
        }
    });
    pane.layouts.insert(resource, views);
    action
}

fn render_process_mode_panel(
    ui: &mut Ui,
    mode: View,
    pane: &mut PaneState,
    input: ProcessPanel<'_>,
    theme: &Theme,
) -> Option<TelemetryAction> {
    let layout = match mode {
        View::List => Some(RowLayout::List),
        View::Apps => Some(RowLayout::Apps),
        View::Tree => Some(RowLayout::Tree),
        _ => None,
    };
    if let Some(layout) = layout {
        return render_process_table(ui, pane, layout, &input, theme);
    }
    let ProcessPanel {
        show_unused,
        shown,
        engine,
        resource,
        is_secondary,
        ..
    } = input;
    let sample = Some(shown.key);
    if pane
        .proc_lens_tree
        .as_ref()
        .is_none_or(|tree| tree.unit != resource.unit())
        || pane.proc_lens_sample != sample
    {
        rebuild_pane_process_tree(pane, &shown.sample.processes, engine, resource);
        pane.proc_lens_sample = sample;
    }
    let vtree = pane.proc_lens_tree.clone()?;
    let focus_vid = if pane.proc_lens_vid < vtree.nodes.len() {
        pane.proc_lens_vid
    } else {
        vtree.root
    };
    let unused = if show_unused && focus_vid == vtree.root && pane.route.filters.is_empty() {
        unused_capacity(shown, resource)
    } else {
        Unused::Hidden
    };
    let renderer = if mode == View::Treemap {
        TreeRenderer::Treemap(&mut pane.proc_treemap_anim, &mut pane.treemap_focus_idx)
    } else {
        TreeRenderer::Sunburst(&mut pane.proc_sunburst_anim, &mut pane.hovered_sunburst_key)
    };
    let inter = TreeView {
        vtree: &vtree,
        tree_version: pane.proc_tree_version,
        focus_vid,
        can_go_up: vtree.get(focus_vid).is_some_and(|n| n.parent.is_some()),
        selected_vid: None,
        unused,
        is_scanning: false,
        takes_keys: pane.takes_keys && !is_secondary,
        change_shares: pane.proc_change_shares.as_deref(),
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
    None
}

pub(crate) fn unused_capacity(shown: &ShownUse, resource: Resource) -> Unused {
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
    let selected = pane.selected_pid == Some(p.pid);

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
                    pane.selected_pid = Some(p.pid);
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

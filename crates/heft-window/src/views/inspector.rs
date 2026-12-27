mod process_details;

use crate::state::{ChangeModeState, HostRuntimeState, PaneState};
use egui::{self, RichText, Ui};
use heft_core::format::format_bytes;
use heft_core::safety::{SafetyVerdict, evaluate_process_safety};
use heft_core::{AmountUnit, Resource};
use heft_lenses::LensEngine;
use heft_ui::tr;
use heft_ui::{PillStyle, Theme, badge, card, pill_button, with_alpha};

pub enum InspectorAction {
    None,
    CollectPath { path: String, bytes: u64 },
    EditMark { dimension: String, path: String },
}

pub struct LensFocus<'a> {
    pub engine: &'a LensEngine,
    pub path: Option<&'a str>,
}

pub fn render_inspector(
    ui: &mut Ui,
    pane: &PaneState,
    host: &HostRuntimeState,
    change: &ChangeModeState,
    lenses: LensFocus<'_>,
    theme: &Theme,
) -> InspectorAction {
    let mut action = InspectorAction::None;
    let engine = lenses.engine;

    card(ui, theme, |ui| {
        ui.label(
            RichText::new(tr!(inspector))
                .size(14.0)
                .strong()
                .color(theme.text),
        );
        ui.separator();

        if !pane.is_in_changes()
            && let Some(resource) = pane.resource_tab.process_resource()
        {
            if let Some(pid) = pane.selected_pid
                && let Some(shown) = &pane.shown_use
                && let snap = shown.sample.as_ref()
                && let Some(proc) = snap.processes.iter().find(|p| p.pid == pid)
            {
                egui::ScrollArea::vertical()
                    .id_salt((pid, proc.start_time))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(if shown.is_past() {
                                proc.name.clone()
                            } else {
                                format!(tr!(pid_fmt), proc.name, proc.pid)
                            })
                            .size(13.5)
                            .strong()
                            .color(theme.text),
                        );
                        ui.label(
                            RichText::new(format!(
                                tr!(cpu_memory_fmt),
                                proc.cpu_pct,
                                format_bytes(proc.effective_memory_bytes())
                            ))
                            .size(12.0)
                            .color(theme.accent),
                        );
                        if let Some(traffic) = proc.network {
                            let unit = Resource::Network.unit();
                            let down = unit.format(traffic.received_per_sec);
                            let up = unit.format(traffic.sent_per_sec);
                            let text = format!(tr!(network_down_up_fmt), down = down, up = up);
                            ui.label(RichText::new(text).size(12.0).color(theme.ok));
                        }
                        if !shown.is_past() {
                            process_details::render_process_details(
                                ui,
                                proc,
                                snap,
                                &host.telemetry_history,
                                theme,
                            );
                        }
                        if let Some(ref exe) = proc.exe {
                            ui.label(
                                RichText::new(format!(tr!(exe_fmt), exe = exe))
                                    .size(11.0)
                                    .color(theme.text_dim),
                            );
                        }
                        if let Some(ref cwd) = proc.cwd {
                            ui.label(
                                RichText::new(format!(tr!(cwd_fmt), cwd = cwd))
                                    .size(11.0)
                                    .color(theme.text_dim),
                            );
                        }

                        render_safety_badge(ui, &evaluate_process_safety(proc), theme);

                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(tr!(multi_lens_explain))
                                .size(12.5)
                                .strong()
                                .color(theme.text),
                        );
                        let explain = engine.explain_process(proc, resource);
                        for row in explain {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("{}:", row.dimension))
                                        .size(11.5)
                                        .color(theme.text_dim),
                                );
                                if let Some(m) = row.mark {
                                    badge(ui, &m, with_alpha(theme.accent, 0.24), theme.text);
                                } else {
                                    ui.label(RichText::new("—").size(11.5).color(theme.text_faint));
                                }
                            });
                        }
                    });
                return;
            }
            ui.label(
                RichText::new(tr!(select_a_process_to_inspect_its_executable_working))
                    .size(12.0)
                    .color(theme.text_dim),
            );
            return;
        }

        if let Some(path) = lenses.path {
            let name = path.rsplit('/').next().unwrap_or(path);
            ui.label(RichText::new(name).size(13.5).strong().color(theme.text));
            ui.label(RichText::new(path).size(11.0).color(theme.text_faint));
            let safety = engine.path_safety(path);
            render_safety_badge(ui, &safety, theme);
            if let Some(chosen) = explain_lenses(ui, engine, path, theme) {
                action = chosen;
            }
            return;
        }

        let vtree_opt = change.diff_vtree.as_ref().filter(|_| pane.is_in_changes());
        let target_vid = change.selected_vid.unwrap_or(change.current_vid);
        let Some(vtree) = vtree_opt else {
            ui.label(
                RichText::new(tr!(scan_a_folder_to_inspect_nodes_and_explain))
                    .size(12.0)
                    .color(theme.text_dim),
            );
            return;
        };
        let Some(node) = vtree.get(target_vid) else {
            return;
        };

        ui.label(
            RichText::new(&node.label)
                .size(13.5)
                .strong()
                .color(theme.text),
        );
        if let (Some(b_str), Some(a_str), Some(d_str)) = (
            node.marks.get("before"),
            node.marks.get("after"),
            node.marks.get("delta"),
        ) && let (Ok(before_b), Ok(after_b), Ok(delta_b)) = (
            b_str.parse::<u64>(),
            a_str.parse::<u64>(),
            d_str.parse::<i64>(),
        ) {
            let dcol = if delta_b > 0 {
                theme.danger
            } else if delta_b < 0 {
                theme.ok
            } else {
                theme.accent
            };
            let unit = AmountUnit::named(node.marks.get("unit"));
            let text = format!(
                "Δ {}  ({} → {})",
                unit.format_change(delta_b),
                unit.format(before_b),
                unit.format(after_b)
            );
            ui.label(RichText::new(text).size(12.0).strong().color(dcol));
        } else {
            ui.label(
                RichText::new(format!(
                    tr!(items_fmt),
                    format_bytes(node.size),
                    node.item_count
                ))
                .size(12.0)
                .color(theme.accent),
            );
        }
        ui.label(
            RichText::new(&node.address)
                .size(11.0)
                .color(theme.text_faint),
        );

        if let Some(ref path) = node.path_hint {
            let safety = engine.path_safety(path);
            render_safety_badge(ui, &safety, theme);

            let still_exists = node
                .marks
                .get("after")
                .and_then(|s| s.parse::<u64>().ok())
                .is_none_or(|b| b > 0);
            let collect_bytes = node
                .marks
                .get("after")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(node.size);

            if !safety.is_protected()
                && still_exists
                && pill_button(
                    ui,
                    ui.scope_id().with("inspector_collect_btn"),
                    tr!(stage_to_collector_2),
                    false,
                    PillStyle::Primary,
                    theme,
                )
                .clicked()
            {
                action = InspectorAction::CollectPath {
                    path: path.clone(),
                    bytes: collect_bytes,
                };
            }

            if let Some(chosen) = explain_lenses(ui, engine, path, theme) {
                action = chosen;
            }
        }
    });

    action
}

fn explain_lenses(
    ui: &mut Ui,
    engine: &LensEngine,
    path: &str,
    theme: &Theme,
) -> Option<InspectorAction> {
    let mut action = None;
    ui.add_space(8.0);
    ui.label(
        RichText::new(tr!(multi_lens_explain))
            .size(12.5)
            .strong()
            .color(theme.text),
    );
    ui.separator();

    let explain = engine.explain_path(path);
    egui::ScrollArea::vertical()
        .id_salt("inspector_explain_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for row in explain {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&row.dimension)
                                .size(12.0)
                                .strong()
                                .color(theme.text_dim),
                        );
                        let text = row.mark.as_deref().unwrap_or(tr!(add_mark));
                        let color = row
                            .mark
                            .as_deref()
                            .map_or(theme.text_faint, |mark| theme.key_color(mark, 0));
                        let button = egui::Button::new(RichText::new(text).size(11.5))
                            .fill(with_alpha(color, 0.25))
                            .corner_radius(heft_ui::cr(8.0));
                        if ui.add(button).on_hover_text(tr!(change_mark)).clicked() {
                            action = Some(InspectorAction::EditMark {
                                dimension: row.dimension.clone(),
                                path: path.to_owned(),
                            });
                        }
                    });
                    if let Some(ref rule) = row.rule {
                        ui.label(
                            RichText::new(format!(tr!(via_fmt), rule = rule))
                                .size(10.5)
                                .color(theme.text_faint),
                        );
                    }
                });
                ui.add_space(3.0);
            }
        });
    action
}

fn render_safety_badge(ui: &mut Ui, safety: &SafetyVerdict, theme: &Theme) {
    ui.add_space(4.0);
    match safety {
        SafetyVerdict::Protected(_) => {
            badge(
                ui,
                tr!(protected),
                with_alpha(theme.danger, 0.25),
                theme.danger,
            );
        }
        SafetyVerdict::Caution(_) => {
            badge(ui, tr!(caution), with_alpha(theme.warn, 0.25), theme.warn);
        }
        SafetyVerdict::Safe => {
            badge(ui, tr!(safe), with_alpha(theme.ok, 0.22), theme.ok);
        }
    }
    if let Some(text) = heft_ui::action_text::safety(safety) {
        let color = if safety.is_protected() {
            theme.danger
        } else {
            theme.warn
        };
        ui.label(RichText::new(text).size(11.0).color(color));
    }
}

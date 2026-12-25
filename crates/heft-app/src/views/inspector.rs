use crate::state::{ChangeModeState, HostRuntimeState, PaneState, ResourceTab};
use egui::{self, RichText, Ui};
use heft_core::format::{format_bytes, format_bytes_signed};
use heft_core::safety::{SafetyVerdict, evaluate_path_safety, evaluate_process_safety};
use heft_lenses::{LensEngine, ProcessMetric};
use heft_ui::tr;
use heft_ui::{PillStyle, Theme, badge, card, pill_button, with_alpha};

pub enum InspectorAction {
    None,
    CollectPath {
        path: String,
        bytes: u64,
    },
    QuickAddRule {
        dimension: String,
        mark: String,
        pattern: String,
    },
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
            && matches!(pane.resource_tab, ResourceTab::Cpu | ResourceTab::Memory)
        {
            let metric = if pane.resource_tab == ResourceTab::Cpu {
                ProcessMetric::Cpu
            } else {
                ProcessMetric::Memory
            };
            if let Some(pid) = pane.selected_pid
                && let Some(snap) = pane
                    .pinned_sample
                    .as_deref()
                    .or(host.telemetry_history.latest())
                && let Some(proc) = snap.processes.iter().find(|p| p.pid == pid)
            {
                ui.label(
                    RichText::new(format!(tr!(pid_fmt), proc.name, proc.pid))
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
                let explain = engine.explain_process(proc, metric);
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
            let safety = evaluate_path_safety(path, Some(&engine.config().home));
            render_safety_badge(ui, &safety, theme);
            if let Some(chosen) = explain_lenses(ui, engine, path, name, theme) {
                action = chosen;
            }
            return;
        }

        let (vtree_opt, target_vid) = if pane.is_in_changes() {
            (
                change.diff_vtree.as_ref(),
                change.selected_vid.unwrap_or(change.current_vid),
            )
        } else {
            (
                pane.virtual_tree.as_ref(),
                pane.selected_vid.unwrap_or(pane.current_vid),
            )
        };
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
            let is_cpu_pct = node.marks.get("unit").is_some_and(|u| u == "milli_pct");
            let text = if is_cpu_pct {
                format!(
                    tr!(cpu_fmt_4),
                    delta_b as f64 / 100.0,
                    before_b as f64 / 100.0,
                    after_b as f64 / 100.0
                )
            } else {
                format!(
                    "Δ {}  ({} → {})",
                    format_bytes_signed(delta_b),
                    format_bytes(before_b),
                    format_bytes(after_b)
                )
            };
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
            let safety = evaluate_path_safety(path, Some(&engine.config().home));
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

            if let Some(chosen) = explain_lenses(ui, engine, path, &node.label, theme) {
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
    label: &str,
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
                        if let Some(ref m) = row.mark {
                            let col = theme.key_color(m, 0);
                            badge(ui, m, with_alpha(col, 0.25), theme.text);
                        } else {
                            ui.label(
                                RichText::new(tr!(unmarked))
                                    .size(11.0)
                                    .color(theme.text_faint),
                            );
                            if ui
                                .small_button(tr!(rule))
                                .on_hover_text(tr!(create_a_quick_exact_path_rule_for_this))
                                .clicked()
                            {
                                action = Some(InspectorAction::QuickAddRule {
                                    dimension: row.dimension.clone(),
                                    mark: label.to_owned(),
                                    pattern: heft_core::format::collapse_home(
                                        path,
                                        &engine.config().home,
                                    ),
                                });
                            }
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

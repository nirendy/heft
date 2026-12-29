mod process_details;

use crate::process_rows::rule_for;
use crate::state::{HostRuntimeState, PaneState};
use crate::views::telemetry::TelemetryAction;
use egui::{self, RichText, Ui};
use heft_application::MarkGroup;
use heft_core::Resource;
use heft_core::format::format_bytes;
use heft_core::safety::{SafetyVerdict, evaluate_process_safety};
use heft_lenses::{LensEngine, LensExplainRow};
use heft_ui::tr;
use heft_ui::{Theme, badge, card, with_alpha};

const LENS_NAME_WIDTH: f32 = 80.0;

pub struct LensFocus<'a> {
    pub engine: &'a LensEngine,
    pub path: Option<&'a str>,
    pub group: Option<&'a MarkGroup>,
}

pub fn render_inspector(
    ui: &mut Ui,
    pane: &PaneState,
    host: &HostRuntimeState,
    lenses: LensFocus<'_>,
    theme: &Theme,
) -> TelemetryAction {
    let mut action = TelemetryAction::None;
    let engine = lenses.engine;

    card(ui, theme, |ui| {
        ui.label(
            RichText::new(tr!(inspector))
                .size(14.0)
                .strong()
                .color(theme.text),
        );
        ui.separator();

        if let Some(resource) = pane.resource_tab.process_resource() {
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
                        for row in engine.explain_process(proc, resource) {
                            if mark_row(ui, &row, theme) {
                                action = TelemetryAction::EditMark {
                                    dimension: row.dimension,
                                    pattern: rule_for(proc),
                                    current: row.mark,
                                };
                            }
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

        if let Some(group) = lenses.group {
            let name = group.mark.as_deref().unwrap_or(tr!(unmarked));
            ui.label(RichText::new(name).size(13.5).strong().color(theme.text));
            let lens = RichText::new(&group.dimension);
            ui.label(lens.size(11.0).color(theme.text_faint));
            let files = format!(tr!(group_files_fmt), count = group.files);
            let size = format!("{} · {files}", format_bytes(group.bytes));
            ui.label(RichText::new(size).size(12.0).color(theme.accent));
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

        ui.label(
            RichText::new(tr!(scan_a_folder_to_inspect_nodes_and_explain))
                .size(12.0)
                .color(theme.text_dim),
        );
    });

    action
}

fn explain_lenses(
    ui: &mut Ui,
    engine: &LensEngine,
    path: &str,
    theme: &Theme,
) -> Option<TelemetryAction> {
    let mut action = None;
    ui.add_space(8.0);
    ui.label(
        RichText::new(tr!(multi_lens_explain))
            .size(12.5)
            .strong()
            .color(theme.text),
    );
    ui.separator();

    egui::ScrollArea::vertical()
        .id_salt("inspector_explain_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for row in engine.explain_path(path) {
                if mark_row(ui, &row, theme) {
                    action = Some(TelemetryAction::EditMark {
                        dimension: row.dimension,
                        pattern: path.to_owned(),
                        current: row.mark,
                    });
                }
            }
        });
    action
}

fn mark_row(ui: &mut Ui, row: &LensExplainRow, theme: &Theme) -> bool {
    let clicked = ui
        .horizontal_wrapped(|ui| {
            let name = RichText::new(&row.dimension).size(12.0).strong();
            let name = egui::Label::new(name.color(theme.text_dim)).truncate();
            let column = egui::vec2(LENS_NAME_WIDTH, ui.spacing().interact_size.y);
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(column, layout, |ui| {
                ui.set_min_size(column);
                ui.add(name);
            });
            let mark = row.mark.as_deref();
            let color = mark.map_or(theme.text_faint, |mark| theme.key_color(mark, 0));
            let text = RichText::new(mark.unwrap_or(tr!(add_mark))).size(11.5);
            let button = egui::Button::new(text)
                .fill(with_alpha(color, 0.25))
                .corner_radius(heft_ui::cr(8.0));
            ui.add(button).on_hover_text(tr!(change_mark)).clicked()
        })
        .inner;
    if let Some(rule) = &row.rule {
        let rule = format!(tr!(via_fmt), rule = rule);
        ui.label(RichText::new(rule).size(10.5).color(theme.text_faint));
    }
    ui.add_space(3.0);
    clicked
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

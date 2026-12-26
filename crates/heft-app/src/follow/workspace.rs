use egui::{RichText, Ui};
use heft_agent::{Investigation, ToolBatch};
use heft_core::format::format_bytes;
use heft_ui::{
    ThemeKind, theme_for, tr,
    visualization::{SunburstAnimator, TreeRenderer, TreeView, TreemapAnimator},
};
use std::io;

#[derive(Default, PartialEq)]
enum View {
    #[default]
    Map,
    Rings,
    List,
}

#[derive(Default)]
pub(super) struct Workspace {
    history: Vec<Investigation>,
    cursor: Option<usize>,
    pending: Option<usize>,
    revision: u32,
    checked: Vec<bool>,
    labels: Vec<String>,
    confirming: bool,
    receipt: String,
    feedback: String,
    chart: Chart,
    pub(super) message: String,
    log_open: bool,
}

#[derive(Default)]
struct Chart {
    view: View,
    map: TreemapAnimator,
    rings: SunburstAnimator,
    focus: Option<usize>,
    hover: Option<u64>,
    tile: usize,
}

fn time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| t.format("%H:%M:%S").to_string())
        .unwrap_or_default()
}

impl Workspace {
    pub(super) fn record(&mut self, report: Investigation) -> io::Result<()> {
        if !report.valid() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if self.history.len() == 32 {
            let drop = usize::from(self.pending == Some(0));
            self.history.remove(drop);
            for index in [&mut self.cursor, &mut self.pending].into_iter().flatten() {
                if *index >= drop {
                    *index = index.saturating_sub(1);
                }
            }
        }
        if let Some(batch) = &report.batch {
            if batch.revision <= self.revision {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let previous = self
                .pending
                .map(|i| &self.history[i])
                .filter(|old| old.machine == report.machine && old.snapshot == report.snapshot)
                .and_then(|r| r.batch.as_ref());
            self.checked = batch
                .rules
                .iter()
                .map(|row| {
                    self.revision == 0
                        || previous
                            .and_then(|b| b.rules.iter().position(|r| r == row))
                            .is_some_and(|i| self.checked[i])
                })
                .collect();
            self.labels = batch.rules.iter().map(|r| r.rule.mark.clone()).collect();
            self.revision = batch.revision;
            self.pending = Some(self.history.len());
            self.log_open = false;
            self.confirming = false;
            self.feedback.clear();
            self.receipt.clear();
        }
        self.history.push(report);
        if self.cursor.is_none() {
            self.chart.focus = None
        }
        Ok(())
    }

    pub(super) fn active(&self) -> bool {
        !self.history.is_empty()
    }

    pub(super) fn status(&self) -> &str {
        if !self.message.is_empty() {
            &self.message
        } else if self.pending.is_some() {
            tr!(pending_rules)
        } else {
            &self.receipt
        }
    }

    fn log(&mut self, left: &mut Ui) {
        left.horizontal(|ui| {
            if ui
                .selectable_label(self.cursor.is_none(), tr!(follow_latest))
                .clicked()
            {
                self.cursor = None;
                self.chart.focus = None;
            }
        });
        egui::ScrollArea::vertical()
            .id_salt("timeline")
            .max_height(142.0)
            .show(left, |ui| {
                for (i, event) in self.history.iter().enumerate().rev() {
                    let title = format!("{}   {}", time(event.recorded), event.view);
                    if ui
                        .selectable_label(i == self.cursor.unwrap_or(self.history.len() - 1), title)
                        .clicked()
                    {
                        self.cursor = Some(i);
                        self.chart.focus = None;
                    }
                }
            });
        left.separator();
        let i = self.cursor.unwrap_or(self.history.len() - 1);
        let event = &self.history[i];
        left.strong(format!(
            "{}   ·   {} UTC",
            event.machine,
            time(event.captured)
        ));
        left.add(egui::Label::new(RichText::new(&event.command).monospace().small()).truncate())
            .on_hover_text(&event.command);
        if !event.note.is_empty() {
            left.label(&event.note);
        }
        self.chart.show(left, event);
    }

    pub(super) fn show(&mut self, ui: &mut Ui) -> Option<Vec<u8>> {
        if !self.message.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr!(agent_answer));
                ui.label(&self.message);
                if ui.small_button(tr!(agent_close)).clicked() {
                    self.message.clear()
                }
            });
        }
        if !self.receipt.is_empty() {
            ui.strong(&self.receipt);
        }
        let Some(idx) = self.pending else {
            self.log(ui);
            return None;
        };
        let mut reply = None;
        ui.columns(2, |cols| {
            let [left, right] = cols else { return };
            left.horizontal(|ui| {
                ui.selectable_value(&mut self.log_open, false, tr!(compare_rules));
                ui.selectable_value(&mut self.log_open, true, tr!(investigation));
            });
            if self.log_open {
                self.log(left)
            }
            let report = &self.history[idx];
            let Some(batch) = &report.batch else { return };
            if !self.log_open {
                egui::ScrollArea::vertical()
                    .id_salt("compare")
                    .show(left, |ui| {
                        comparison(ui, report, batch, &self.checked);
                    });
            }
            let result = egui::ScrollArea::vertical()
                .id_salt(("batch", self.revision))
                .show(right, |ui| {
                    ui.heading(format!(tr!(tool_revision), id = batch.revision));
                    review(
                        ui,
                        batch,
                        &mut self.checked,
                        &mut self.labels,
                        &mut self.confirming,
                        &mut self.feedback,
                    )
                });
            if let Some(choice) = result.inner {
                reply = self.decide(choice)
            }
        });
        reply
    }

    fn decide(&mut self, choice: Choice) -> Option<Vec<u8>> {
        let report = &self.history[self.pending?];
        let batch = report.batch.as_ref()?;
        let selected: Vec<_> = batch
            .rules
            .iter()
            .zip(&self.checked)
            .filter_map(|(row, checked)| (*checked && choice == Choice::Approve).then_some(row))
            .collect();
        if choice == Choice::Approve && (!self.confirming || selected.is_empty()) {
            return None;
        }
        let edits: Vec<_> = batch
            .rules
            .iter()
            .zip(&self.labels)
            .filter(|&(row, label)| label != &row.rule.mark)
            .map(|(row, label)| serde_json::json!({"pattern":row.rule.pattern,"mark":label.trim()}))
            .collect();
        if choice == Choice::Approve && !edits.is_empty() {
            return None;
        }
        let mut bytes = serde_json::to_vec(&serde_json::json!({
            "decision":choice,"machine":report.machine,"snapshot":report.snapshot,
            "revision":batch.revision,"selected":selected,
            "edits":if choice==Choice::Revise {edits}else{Vec::new()},
            "feedback":if choice==Choice::Revise {self.feedback.trim()}else{""}
        }))
        .ok()?;
        bytes.push(b'\n');
        self.receipt = match choice {
            Choice::Approve => format!(tr!(rules_sent), count = selected.len()),
            Choice::Decline => tr!(rules_declined).into(),
            Choice::Revise => tr!(feedback_sent).into(),
        };
        self.confirming = false;
        self.feedback.clear();
        if choice != Choice::Revise {
            self.pending = None
        }
        Some(bytes)
    }
}

#[derive(serde::Serialize, PartialEq, Copy, Clone)]
#[serde(rename_all = "snake_case")]
enum Choice {
    Approve,
    Decline,
    Revise,
}

fn rule_color(i: usize) -> egui::Color32 {
    let theme = theme_for(ThemeKind::Obsidian);
    let [r, g, b] = theme.wheel[i % theme.wheel.len()];
    egui::Color32::from_rgb(r, g, b)
}

fn comparison(ui: &mut Ui, report: &Investigation, batch: &ToolBatch, checked: &[bool]) {
    let root = &report.tree.nodes[report.tree.root];
    let total = root.size;
    let mut parts: Vec<(egui::Color32, &str, u64)> = Vec::new();
    for (i, row) in batch.rules.iter().enumerate().filter(|(i, _)| checked[*i]) {
        let bytes = row.matches.iter().map(|p| p.bytes).sum::<u64>();
        if let Some(part) = parts.iter_mut().find(|p| p.1 == row.rule.mark) {
            part.2 += bytes;
        } else {
            parts.push((rule_color(i), &row.rule.mark, bytes));
        }
    }
    let named = parts.iter().map(|p| p.2).sum::<u64>();
    let remaining = total - named;
    ui.add_space(10.0);
    ui.label(RichText::new(tr!(tool_goal)).size(23.0).strong());
    ui.label(format!(
        tr!(sample_context),
        host = report.machine,
        when = time(report.captured),
        count = root.item_count
    ));
    ui.add_space(10.0);
    let neutral = ui.visuals().weak_text_color();
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.strong(tr!(current_rules));
        ui.label(format!(tr!(unassigned_size), size = format_bytes(total)));
    });
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 104.0), egui::Sense::hover());
    let paint = ui.painter_at(rect);
    let top = rect.top();
    let bottom = rect.bottom();
    let mut x = rect.left();
    for &(color, mark, bytes) in
        parts
            .iter()
            .chain(std::iter::once(&(neutral, tr!(unmarked), remaining)))
    {
        let end = (x + rect.width() * bytes as f32 / total.max(1) as f32).min(rect.right());
        if end - x > 1.0 {
            let area = egui::Rect::from_min_max(egui::pos2(x, top), egui::pos2(end, bottom));
            paint.rect_filled(area, 0.0, color.gamma_multiply(0.15));
            paint.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x, bottom - 28.0),
                    egui::pos2(end - 1.0, bottom),
                ),
                2.0,
                color,
            );
            ui.interact(
                area,
                ui.scope_id().with(("portion", x.to_bits())),
                egui::Sense::hover(),
            )
            .on_hover_text(format!("{} · {}", mark, format_bytes(bytes)));
        }
        x = end;
    }
    paint.rect_filled(
        egui::Rect::from_min_size(rect.min, egui::vec2(width, 28.0)),
        2.0,
        neutral,
    );
    ui.horizontal(|ui| {
        ui.strong(tr!(with_selection));
        ui.label(format!(
            tr!(unassigned_size),
            size = format_bytes(remaining)
        ));
    });
    ui.add_space(5.0);
    egui::Grid::new("tool_totals")
        .spacing([18.0, 12.0])
        .show(ui, |ui| {
            ui.strong(tr!(tool_column));
            ui.strong(tr!(current_rules));
            ui.strong(tr!(with_selection));
            ui.strong(tr!(delta_column));
            ui.end_row();
            for &(color, mark, bytes) in &parts {
                let base = batch
                    .before
                    .as_ref()
                    .map(|m| m.get(mark).copied().unwrap_or_default());
                ui.horizontal(|ui| {
                    let (r, _) =
                        ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 2.0, color);
                    ui.add_sized([95.0, 18.0], egui::Label::new(mark).truncate())
                        .on_hover_text(mark);
                });
                ui.label(base.map_or_else(|| "—".into(), format_bytes));
                ui.label(
                    base.map_or_else(|| "—".into(), |v| format_bytes(v.saturating_add(bytes))),
                );
                ui.label(format!("+{}", format_bytes(bytes)));
                ui.end_row();
            }
            ui.strong(tr!(unmarked));
            ui.label(format_bytes(total));
            ui.label(format_bytes(remaining));
            ui.label(format!("−{}", format_bytes(named)));
            ui.end_row();
        });
    ui.separator();
    ui.label(
        RichText::new(format!(tr!(reclassified_size), size = format_bytes(named)))
            .size(18.0)
            .strong(),
    );
    ui.label(tr!(ram_unchanged));
    ui.weak(format!(tr!(pinned_sample), id = report.snapshot));
}

fn review(
    ui: &mut Ui,
    batch: &ToolBatch,
    checked: &mut [bool],
    labels: &mut [String],
    confirm: &mut bool,
    feedback: &mut String,
) -> Option<Choice> {
    let theme = theme_for(ThemeKind::Obsidian);
    if !*confirm {
        ui.horizontal(|ui| {
            if ui.small_button(tr!(choose_all)).clicked() {
                checked.fill(true);
            }
            if ui.small_button(tr!(clear)).clicked() {
                checked.fill(false);
            }
        });
    }
    ui.label(if *confirm {
        tr!(confirm_rules)
    } else {
        tr!(tool_preview)
    });

    let mut count = 0;
    let mut choice = None;
    for (index, ((row, enabled), label)) in batch
        .rules
        .iter()
        .zip(checked)
        .zip(labels.iter_mut())
        .enumerate()
    {
        if *confirm && !*enabled {
            continue;
        }
        let bytes = row.matches.iter().map(|p| p.bytes).sum::<u64>();
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if *confirm {
                ui.strong(&row.rule.mark);
            } else {
                ui.checkbox(enabled, "");
                ui.add(
                    egui::TextEdit::singleline(label)
                        .desired_width(108.0)
                        .char_limit(50),
                );
            }
            ui.colored_label(rule_color(index), format_bytes(bytes));
            if *confirm {
                ui.monospace(&row.rule.pattern);
            } else {
                ui.monospace(&row.matches[0].name);
            }
        });
        if *enabled {
            count += 1
        }
        ui.label(&row.rule.why);
        ui.collapsing(
            format!(
                tr!(matched_processes),
                count = row.matches.len(),
                mark = row.rule.mark
            ),
            |ui| {
                ui.monospace(&row.rule.pattern);
                for p in &row.matches {
                    ui.small(&p.executable);
                    ui.monospace(format!(
                        "{}  {}  ·  {}  ·  {} → {}",
                        p.pid,
                        p.name,
                        format_bytes(p.bytes),
                        p.activity.as_deref().unwrap_or(tr!(unmarked)),
                        row.rule.mark
                    ));
                }
            },
        );
    }
    ui.separator();
    let edited = labels
        .iter()
        .zip(&batch.rules)
        .any(|(s, r)| s != &r.rule.mark);
    if edited {
        ui.colored_label(theme.warn, tr!(needs_revision));
    } else {
        ui.small(tr!(rule_scope));
    }
    if *confirm {
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr!(back)).clicked() {
                *confirm = false;
            }
            if ui
                .button(format!(tr!(approve_selected), count = count))
                .clicked()
            {
                choice = Some(Choice::Approve)
            }
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    count > 0 && !edited,
                    egui::Button::new(format!(tr!(review_selected), count = count)),
                )
                .clicked()
            {
                *confirm = true;
            }
            if ui.button(tr!(decline_all)).clicked() {
                choice = Some(Choice::Decline)
            }
        });
        ui.add(
            egui::TextEdit::singleline(feedback)
                .hint_text(tr!(revision_hint))
                .char_limit(512)
                .desired_width(f32::INFINITY),
        );
        if ui
            .add_enabled(
                (edited || !feedback.trim().is_empty())
                    && labels.iter().all(|s| !s.trim().is_empty()),
                egui::Button::new(tr!(ask_revision)),
            )
            .clicked()
        {
            choice = Some(Choice::Revise)
        }
    }
    choice
}

impl Chart {
    fn show(&mut self, ui: &mut Ui, event: &Investigation) {
        let tree = &event.tree;
        let id = self
            .focus
            .filter(|i| *i < tree.nodes.len())
            .unwrap_or(tree.root);
        let node = &tree.nodes[id];
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.view, View::Map, tr!(treemap));
            ui.selectable_value(&mut self.view, View::Rings, tr!(sunburst));
            ui.selectable_value(&mut self.view, View::List, tr!(list));
            if node.parent.is_some() && ui.button(tr!(back)).clicked() {
                self.focus = node.parent;
            }
        });
        let value = |n: u64| {
            if tree.is_byte_unit {
                format_bytes(n)
            } else {
                format!("{:.1}%", n as f64 / 100.0)
            }
        };
        ui.strong(format!("{}  ·  {}", node.label, value(node.size)));
        if self.view == View::List {
            egui::ScrollArea::vertical()
                .id_salt(("entries", id))
                .show(ui, |ui| {
                    for &child in &node.children {
                        let n = &tree.nodes[child];
                        if ui
                            .selectable_label(false, format!("{}    {}", value(n.size), n.label))
                            .clicked()
                            && !n.children.is_empty()
                        {
                            self.focus = Some(child)
                        }
                    }
                });
            return;
        }
        let renderer = if self.view == View::Map {
            TreeRenderer::Treemap(&mut self.map, &mut self.tile)
        } else {
            TreeRenderer::Sunburst(&mut self.rings, &mut self.hover)
        };
        let result = TreeView {
            vtree: tree,
            tree_version: event.recorded as u64,
            focus_vid: id,
            selected_vid: None,
            free_bytes: 0,
            is_scanning: false,
            takes_keys: false,
        }
        .show(ui, renderer, &theme_for(ThemeKind::Obsidian));
        if let Some(child) = result.clicked_vid
            && !tree.nodes[child].children.is_empty()
        {
            self.focus = Some(child)
        }
        if result.go_up {
            self.focus = node.parent
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn report(revision: u32) -> Investigation {
        let rows:Vec<_>=["alpha","beta"].iter().enumerate().map(|(i,name)|json!({
            "rule":{"mark":name,"pattern":format!("**/bin/{name}"),"why":"fixture"},
            "matches":[{"pid":i+1,"name":name,"executable":format!("/bin/{name}"),"bytes":40,"activity":null}]
        })).collect();
        serde_json::from_value(json!({
            "machine":"demo","snapshot":"first","captured":1,"recorded":2,"command":"heft","view":"Memory","note":"",
            "tree":{"root":0,"nodes":[{"id":0,"parent":null,"children":[],"label":"demo","address":"root","size":100,"secondary_metric":0.0,"item_count":2,"kind":"Root","color_key":"demo","marks":{}}],"unit_label":"Memory","is_byte_unit":true},
            "batch":{"revision":revision,"rules":rows}
        })).unwrap()
    }

    #[test]
    fn approval_is_pinned_and_contains_only_confirmed_rules() {
        let mut w = Workspace::default();
        w.record(report(1)).unwrap();
        assert_eq!(w.checked, [true, true]);
        w.checked[1] = false;
        assert!(w.decide(Choice::Approve).is_none());
        w.confirming = true;
        for _ in 0..35 {
            let mut latest = report(1);
            latest.machine = "another".into();
            latest.batch = None;
            w.record(latest).unwrap();
        }
        let reply: Value = serde_json::from_slice(&w.decide(Choice::Approve).unwrap()).unwrap();
        assert_eq!(reply["machine"], "demo");
        assert_eq!(reply["selected"].as_array().unwrap().len(), 1);
        assert_eq!(reply["selected"][0]["rule"]["mark"], "alpha");
        assert!(w.decide(Choice::Approve).is_none());
        assert!(w.record(report(1)).is_err());
    }

    #[test]
    fn edits_request_review_and_only_unchanged_choices_survive() {
        let mut w = Workspace::default();
        w.record(report(1)).unwrap();
        w.checked.fill(true);
        w.labels[0] = "renamed".into();
        w.confirming = true;
        assert!(w.decide(Choice::Approve).is_none());
        let reply: Value = serde_json::from_slice(&w.decide(Choice::Revise).unwrap()).unwrap();
        assert_eq!(reply["decision"], "revise");
        assert_eq!(reply["edits"][0]["mark"], "renamed");
        assert_eq!(reply["selected"], json!([]));
        let mut next = report(2);
        next.batch.as_mut().unwrap().rules[0].rule.mark = "renamed".into();
        w.record(next).unwrap();
        assert_eq!(w.checked, [false, true]);
        let reply: Value = serde_json::from_slice(&w.decide(Choice::Decline).unwrap()).unwrap();
        assert_eq!(reply["selected"], json!([]));
        assert!(w.pending.is_none());
    }

    #[test]
    fn invalid_chart_and_overlapping_processes_are_rejected() {
        let mut r = report(1);
        r.tree.nodes[0].children.push(9);
        assert!(!r.valid());
        let mut r = report(1);
        r.batch.as_mut().unwrap().rules[1].matches[0].pid = 1;
        assert!(!r.valid());
    }
}

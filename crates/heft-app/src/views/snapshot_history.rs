use super::changes::ChangesAction;
use crate::state::{ChangeModeState, HostRuntimeState, SnapshotEdit, SnapshotHistory};
use chrono::{Local, TimeZone};
use egui::{Key, RichText, Ui};
use heft_core::HostId;
use heft_core::format::format_bytes;
use heft_core::snapshot::{ChangeResource, SnapshotMeta};
use heft_ui::{IconKind, Theme, card, icon_button, tr, with_alpha};
use std::collections::HashMap;

pub(super) fn render_history(
    ui: &mut Ui,
    change: &mut ChangeModeState,
    resource: ChangeResource,
    hosts: &HashMap<HostId, HostRuntimeState>,
    theme: &Theme,
) -> ChangesAction {
    let mut action = ChangesAction::None;
    let history = &mut change.history;
    let snapshots = &change.snapshots;
    let first = history
        .first
        .as_ref()
        .and_then(|id| snapshots.iter().find(|m| m.id == *id));
    if first.is_none() {
        history.first = None;
    }
    card(ui, theme, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.heading(tr!(history_title));
            if ui.button(tr!(history_return)).clicked() {
                change.show_manager = false;
                history.first = None;
                history.edit = None;
            }
            if ui.button(tr!(refresh)).clicked() {
                action = ChangesAction::RefreshList;
            }
        });
        filters(ui, history, snapshots, hosts);
        if let Some(m) = first {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    theme.accent,
                    format!(
                        tr!(history_choose),
                        m.host_name,
                        format_timestamp(m.created_at_ms)
                    ),
                );
                if ui.button(tr!(cancel)).clicked() {
                    history.first = None;
                }
            });
        }
        if let Some(edit) = &mut history.edit {
            let id = match edit {
                SnapshotEdit::Rename { id, .. } | SnapshotEdit::Delete(id) => id,
            };
            if let Some(meta) = snapshots.iter().find(|m| m.id == *id) {
                if let Some(result) = edit_snapshot(ui, edit, meta, theme) {
                    action = result;
                    history.edit = None;
                }
            } else {
                history.edit = None;
            }
        }
    });
    ui.add_space(6.0);
    let query = history.query.trim().to_lowercase();
    let mut rows: Vec<_> = snapshots
        .iter()
        .filter(|m| {
            (!history.pinned || m.pinned)
                && history.host.as_ref().is_none_or(|h| h == &m.host_id)
                && history.resource.is_none_or(|r| m.includes(r))
                && (query.is_empty()
                    || m.label.to_lowercase().contains(&query)
                    || m.root_path.to_lowercase().contains(&query)
                    || m.host_name.to_lowercase().contains(&query)
                    || format_timestamp(m.created_at_ms)
                        .to_lowercase()
                        .contains(&query))
        })
        .collect();
    if history.oldest_first {
        rows.reverse();
    }
    ui.horizontal_wrapped(|ui| {
        ui.small(format!(tr!(history_matches), rows.len(), snapshots.len()));
        if rows.len() != snapshots.len() && ui.link(tr!(history_clear)).clicked() {
            history.query.clear();
            history.host = None;
            history.resource = None;
            history.pinned = false;
        }
    });
    if rows.is_empty() {
        ui.label(if snapshots.is_empty() {
            tr!(no_snapshots_found)
        } else {
            tr!(history_none)
        });
    }
    let preferred = history.resource.unwrap_or(resource);
    egui::ScrollArea::vertical()
        .id_salt("snapshot_history")
        .auto_shrink([false, false])
        .show_rows(ui, 58.0, rows.len(), |ui, range| {
            for i in range {
                let m = rows[i];
                let selected = first.is_some_and(|a| a.id == m.id);
                let fill = if selected {
                    with_alpha(theme.accent, 0.18)
                } else if i.is_multiple_of(2) {
                    theme.surface_hi
                } else {
                    theme.surface
                };
                ui.push_id(&m.id, |ui| {
                    egui::Frame::new()
                        .fill(fill)
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(6, 4))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal_centered(|ui| {
                                ui.set_height(50.0);
                                if icon_button(
                                    ui,
                                    ui.scope_id().with("pin"),
                                    IconKind::Pin,
                                    24.0,
                                    m.pinned,
                                    if m.pinned {
                                        tr!(unpin_snapshot)
                                    } else {
                                        tr!(pin_snapshot)
                                    },
                                    theme,
                                )
                                .clicked()
                                {
                                    action = ChangesAction::TogglePin(m.id.clone());
                                }
                                let wide = ui.available_width() > 680.0;
                                let date = Local.timestamp_millis_opt(m.created_at_ms).single();
                                let day = date
                                    .map(|d| d.format(tr!(history_date)).to_string())
                                    .unwrap_or_default();
                                let time = date
                                    .map(|d| d.format(tr!(history_time)).to_string())
                                    .unwrap_or_default();
                                lines(ui, 100.0, &day, &time, theme);
                                let summary = metrics(m);
                                let width = (ui.available_width()
                                    - if wide { 410.0 } else { 248.0 })
                                .max(72.0);
                                let detail = if wide {
                                    m.label.clone()
                                } else {
                                    format!("{} · {}", summary, m.label)
                                };
                                lines(ui, width, &m.host_name, &detail, theme);
                                if wide {
                                    lines(ui, 150.0, &summary, &m.root_path, theme);
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.menu_button(tr!(history_more), |ui| {
                                            if ui.button(tr!(rename)).clicked() {
                                                history.edit = Some(SnapshotEdit::Rename {
                                                    id: m.id.clone(),
                                                    name: m.label.clone(),
                                                });
                                                ui.close();
                                            }
                                            if ui
                                                .add_enabled(
                                                    !m.pinned,
                                                    egui::Button::new(
                                                        RichText::new(tr!(delete))
                                                            .color(theme.danger),
                                                    ),
                                                )
                                                .clicked()
                                            {
                                                history.edit =
                                                    Some(SnapshotEdit::Delete(m.id.clone()));
                                                ui.close();
                                            }
                                        });
                                        let resource = common_resource(m, first, preferred);
                                        let label = if selected {
                                            tr!(history_first)
                                        } else if first.is_some() {
                                            tr!(history_second)
                                        } else {
                                            tr!(compare)
                                        };
                                        if ui
                                            .add_enabled(
                                                resource.is_some(),
                                                egui::Button::new(label).selected(selected),
                                            )
                                            .on_disabled_hover_text(tr!(history_mismatch))
                                            .clicked()
                                        {
                                            match (first, resource) {
                                                (Some(a), Some(resource)) if !selected => {
                                                    let (before, after) =
                                                        if a.created_at_ms <= m.created_at_ms {
                                                            (a, m)
                                                        } else {
                                                            (m, a)
                                                        };
                                                    action = ChangesAction::CompareSaved {
                                                        before: before.id.clone(),
                                                        after: after.id.clone(),
                                                        resource,
                                                    };
                                                }
                                                _ => {
                                                    history.first =
                                                        (!selected).then(|| m.id.clone())
                                                }
                                            }
                                        }
                                        if let Some(r) = common_resource(m, None, preferred)
                                            && ui
                                                .add_enabled(
                                                    hosts.contains_key(&m.host_id),
                                                    egui::Button::new(tr!(history_open)),
                                                )
                                                .on_hover_text(tr!(open_saved_snapshot))
                                                .on_disabled_hover_text(tr!(history_no_host))
                                                .clicked()
                                        {
                                            action = ChangesAction::Open(m.id.clone(), r);
                                        }
                                    },
                                );
                            });
                        });
                });
            }
        });
    action
}

fn filters(
    ui: &mut Ui,
    history: &mut SnapshotHistory,
    snapshots: &[SnapshotMeta],
    hosts: &HashMap<HostId, HostRuntimeState>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut history.query)
                .hint_text(tr!(history_search))
                .desired_width(202.0),
        );
        let host_name = |id: &HostId| {
            hosts
                .get(id)
                .map(|h| h.profile.label.clone())
                .unwrap_or_else(|| id.to_string())
        };
        egui::ComboBox::from_id_salt("history_host")
            .selected_text(
                history
                    .host
                    .as_ref()
                    .map(host_name)
                    .unwrap_or_else(|| tr!(history_all_hosts).into()),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut history.host, None, tr!(history_all_hosts));
                let mut seen = std::collections::HashSet::new();
                for m in snapshots {
                    if seen.insert(&m.host_id) {
                        ui.selectable_value(
                            &mut history.host,
                            Some(m.host_id.clone()),
                            host_name(&m.host_id),
                        );
                    }
                }
            });
        egui::ComboBox::from_id_salt("history_resource")
            .selected_text(
                history
                    .resource
                    .map(|r| r.label())
                    .unwrap_or(tr!(history_all_resources)),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut history.resource, None, tr!(history_all_resources));
                for r in ChangeResource::ALL {
                    ui.selectable_value(&mut history.resource, Some(r), r.label());
                }
            });
        ui.checkbox(&mut history.pinned, tr!(history_pinned));
        if ui
            .button(if history.oldest_first {
                tr!(history_oldest)
            } else {
                tr!(history_newest)
            })
            .clicked()
        {
            history.oldest_first = !history.oldest_first;
        }
    });
}

fn common_resource(
    m: &SnapshotMeta,
    first: Option<&SnapshotMeta>,
    preferred: ChangeResource,
) -> Option<ChangeResource> {
    let r = if let Some(a) = first {
        if a.host_id != m.host_id {
            return None;
        }
        if a.includes(preferred) {
            preferred
        } else {
            ChangeResource::ALL.into_iter().find(|r| a.includes(*r))?
        }
    } else if m.includes(preferred) {
        preferred
    } else {
        ChangeResource::ALL.into_iter().find(|r| m.includes(*r))?
    };
    (m.includes(r)
        && (r != ChangeResource::Disk || first.is_none_or(|a| a.root_path == m.root_path)))
    .then_some(r)
}

fn lines(ui: &mut Ui, width: f32, title: &str, subtitle: &str, theme: &Theme) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, 44.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_width(width);
            ui.add(egui::Label::new(RichText::new(title).strong().color(theme.text)).truncate())
                .on_hover_text(title);
            ui.add(
                egui::Label::new(RichText::new(subtitle).small().color(theme.text_dim)).truncate(),
            )
            .on_hover_text(subtitle);
        },
    );
}

fn edit_snapshot(
    ui: &mut Ui,
    edit: &mut SnapshotEdit,
    m: &SnapshotMeta,
    theme: &Theme,
) -> Option<ChangesAction> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(format!(
            "{} · {}",
            m.host_name,
            format_timestamp(m.created_at_ms)
        ));
        match edit {
            SnapshotEdit::Rename { name, .. } => {
                let response = ui.text_edit_singleline(name);
                let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if (ui.button(tr!(save)).clicked() || enter) && !name.trim().is_empty() {
                    action = Some(ChangesAction::RenameSnapshot {
                        id: m.id.clone(),
                        label: name.trim().into(),
                    });
                }
            }
            SnapshotEdit::Delete(_) => {
                ui.label(&m.label);
                ui.colored_label(theme.warn, tr!(history_delete));
                if ui
                    .add_enabled(
                        !m.pinned,
                        egui::Button::new(
                            RichText::new(tr!(delete_permanently)).color(theme.danger),
                        ),
                    )
                    .clicked()
                {
                    action = Some(ChangesAction::DeleteSnapshot(m.id.clone()));
                }
            }
        }
        if ui.button(tr!(cancel)).clicked() {
            action = Some(ChangesAction::None);
        }
    });
    action
}

fn metrics(m: &SnapshotMeta) -> String {
    let mut parts = Vec::new();
    if m.includes_disk() {
        parts.push(format_bytes(m.total_bytes));
    }
    if let Some(cpu) = m.cpu_pct {
        parts.push(format!(tr!(cpu_fmt_3), c = cpu));
    }
    if let Some(mem) = m.mem_used_bytes {
        parts.push(format!(tr!(ram_fmt), format_bytes(mem)));
    }
    parts.join(" · ")
}

pub(super) fn format_timestamp(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|d| d.format(tr!(history_short)).to_string())
        .unwrap_or_else(|| ms.to_string())
}

pub(super) fn snapshot_label(m: &SnapshotMeta, resource: ChangeResource) -> String {
    let metric = match resource {
        ChangeResource::Disk => Some(format_bytes(m.total_bytes)),
        ChangeResource::Cpu => m.cpu_pct.map(|c| format!(tr!(cpu_fmt_3), c = c)),
        ChangeResource::Memory => m
            .mem_used_bytes
            .map(|mem| format!(tr!(ram_fmt), format_bytes(mem))),
    };
    format!(
        "{} · {} · {} · {}",
        format_timestamp(m.created_at_ms),
        m.host_name,
        metric.unwrap_or_default(),
        m.label
    )
}

use chrono::{Local, TimeZone};
use egui::{self, RichText, Stroke, Ui};
use heft_core::HostId;
use heft_core::format::format_bytes;
use heft_core::snapshot::{ChangeResource, SnapshotMeta, SnapshotScope};
use heft_ui::tr;
use heft_ui::{IconKind, PillStyle, Theme, badge, cr, icon_pill_button, pill_button, with_alpha};

pub enum SnapshotStripAction {
    None,
    OpenSaveModal(SnapshotScope),
    CompareWithLive {
        snapshot_id: String,
        resource: ChangeResource,
    },
    OpenChanges(ChangeResource),
}

pub fn render_snapshot_strip(
    ui: &mut Ui,
    snapshots: &[SnapshotMeta],
    host_id: &HostId,
    filter_resource: Option<ChangeResource>,
    theme: &Theme,
) -> SnapshotStripAction {
    let mut action = SnapshotStripAction::None;

    let matching: Vec<&SnapshotMeta> = snapshots
        .iter()
        .filter(|m| &m.host_id == host_id)
        .filter(|m| match filter_resource {
            None => true,
            Some(ChangeResource::Disk) => m.includes_disk(),
            Some(ChangeResource::Cpu) => m.includes_cpu(),
            Some(ChangeResource::Memory) => m.includes_memory(),
        })
        .take(4)
        .collect();

    let save_scope = match filter_resource {
        None => SnapshotScope::all(),
        Some(ChangeResource::Disk) => SnapshotScope::disk_only(),
        Some(ChangeResource::Cpu) => SnapshotScope::from_parts(false, true, false),
        Some(ChangeResource::Memory) => SnapshotScope::from_parts(false, false, true),
    };
    let default_change_res = filter_resource.unwrap_or_else(|| {
        if matching.first().is_some_and(|m| m.includes_disk()) {
            ChangeResource::Disk
        } else if matching.first().is_some_and(|m| m.includes_memory()) {
            ChangeResource::Memory
        } else {
            ChangeResource::Cpu
        }
    });

    egui::Frame::new()
        .fill(with_alpha(theme.surface_hi, 0.55))
        .stroke(Stroke::new(1.0_f32, with_alpha(theme.stroke, 0.7)))
        .corner_radius(cr(8.0))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let (icon_r, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
                heft_ui::paint_icon(ui.painter(), icon_r, IconKind::Snapshot, theme.accent, 1.5);
                ui.label(
                    RichText::new(tr!(snapshots))
                        .size(11.5)
                        .strong()
                        .color(theme.text),
                );

                if matching.is_empty() {
                    ui.label(
                        RichText::new(tr!(none_captured_yet_for_this_view))
                            .size(11.0)
                            .color(theme.text_faint),
                    );
                } else {
                    for meta in &matching {
                        let summary = match filter_resource {
                            Some(ChangeResource::Cpu) => {
                                format!(tr!(cpu_fmt_5), meta.cpu_pct.unwrap_or(0.0))
                            }
                            Some(ChangeResource::Memory) => {
                                format!(
                                    tr!(ram_fmt),
                                    format_bytes(meta.mem_used_bytes.unwrap_or(0))
                                )
                            }
                            Some(ChangeResource::Disk) => format_bytes(meta.total_bytes),
                            None => {
                                if meta.includes_disk() {
                                    format_bytes(meta.total_bytes)
                                } else if let Some(mem) = meta.mem_used_bytes {
                                    format!(tr!(ram_fmt), format_bytes(mem))
                                } else {
                                    format!(tr!(cpu_fmt_5), meta.cpu_pct.unwrap_or(0.0))
                                }
                            }
                        };
                        let chip_text = format!(
                            "{} · {} ({})",
                            meta.label,
                            summary,
                            format_short_time(meta.created_at_ms)
                        );
                        if pill_button(
                            ui,
                            ui.scope_id().with(("strip_snap", &meta.id)),
                            &chip_text,
                            false,
                            PillStyle::Subtle,
                            theme,
                        )
                        .on_hover_text(tr!(compare_this_snapshot_against_live_current_state_in))
                        .clicked()
                        {
                            let target_res = filter_resource.unwrap_or_else(|| {
                                if meta.includes_disk() {
                                    ChangeResource::Disk
                                } else if meta.includes_memory() {
                                    ChangeResource::Memory
                                } else {
                                    ChangeResource::Cpu
                                }
                            });
                            action = SnapshotStripAction::CompareWithLive {
                                snapshot_id: meta.id.clone(),
                                resource: target_res,
                            };
                        }
                    }
                    badge(
                        ui,
                        &format!("{}", matching.len()),
                        theme.surface,
                        theme.text_dim,
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_pill_button(
                        ui,
                        ui.scope_id().with("strip_changes_btn"),
                        IconKind::Diff,
                        tr!(changes),
                        false,
                        PillStyle::Subtle,
                        theme,
                    )
                    .clicked()
                    {
                        action = SnapshotStripAction::OpenChanges(default_change_res);
                    }
                    if icon_pill_button(
                        ui,
                        ui.scope_id().with("strip_save_btn"),
                        IconKind::Plus,
                        tr!(snapshot),
                        false,
                        PillStyle::Primary,
                        theme,
                    )
                    .clicked()
                    {
                        action = SnapshotStripAction::OpenSaveModal(save_scope);
                    }
                });
            });
        });

    action
}

fn format_short_time(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|dt| dt.format(tr!(h_m)).to_string())
        .unwrap_or_else(|| ms.to_string())
}

use crate::state::snapshot_scope_for;
use chrono::{Local, TimeZone};
use egui::{self, RichText, Stroke, Ui};
use heft_core::HostId;
use heft_core::Resource;
use heft_core::snapshot::{SnapshotMeta, SnapshotScope};
use heft_ui::tr;
use heft_ui::{IconKind, PillStyle, Theme, badge, cr, icon_pill_button, pill_button, with_alpha};

pub enum SnapshotStripAction {
    None,
    OpenSaveModal(SnapshotScope),
    CompareWithLive {
        snapshot_id: String,
        resource: Resource,
    },
    OpenChanges(Resource),
}

pub fn amount_text(meta: &SnapshotMeta, resource: Resource) -> String {
    let amount = resource.unit().format(meta.amount(resource));
    match resource {
        Resource::Disk => amount,
        _ => format!("{} {amount}", resource.label()),
    }
}

pub fn render_snapshot_strip(
    ui: &mut Ui,
    snapshots: &[SnapshotMeta],
    host_id: &HostId,
    filter_resource: Option<Resource>,
    theme: &Theme,
) -> SnapshotStripAction {
    let mut action = SnapshotStripAction::None;

    let matching: Vec<&SnapshotMeta> = snapshots
        .iter()
        .filter(|m| &m.host_id == host_id)
        .filter(|m| filter_resource.is_none_or(|resource| m.includes(resource)))
        .take(4)
        .collect();

    let save_scope = snapshot_scope_for(filter_resource);
    let default_change_res = filter_resource.unwrap_or_else(|| {
        let newest = matching.first();
        newest.map_or(Resource::Disk, |meta| meta.main_resource())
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
                        let of = filter_resource.unwrap_or_else(|| meta.main_resource());
                        let summary = amount_text(meta, of);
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
                            action = SnapshotStripAction::CompareWithLive {
                                snapshot_id: meta.id.clone(),
                                resource: of,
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

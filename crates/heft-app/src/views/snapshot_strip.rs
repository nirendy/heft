use super::snapshot_history::snapshot_label;
use egui::{self, RichText, Stroke, Ui};
use heft_core::HostId;

use heft_core::snapshot::{ChangeResource, SnapshotMeta, SnapshotScope};
use heft_ui::tr;
use heft_ui::{IconKind, PillStyle, Theme, cr, icon_pill_button, with_alpha};

pub enum SnapshotStripAction {
    None,
    OpenSaveModal(SnapshotScope),
    Open {
        snapshot_id: String,
        resource: ChangeResource,
    },
    OpenChanges(ChangeResource),
    History(ChangeResource),
}

pub fn render_snapshot_strip(
    ui: &mut Ui,
    snapshots: &[SnapshotMeta],
    host_id: &HostId,
    resource: ChangeResource,
    theme: &Theme,
) -> SnapshotStripAction {
    let mut action = SnapshotStripAction::None;

    let matching = snapshots
        .iter()
        .filter(|m| &m.host_id == host_id && m.includes(resource));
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

                let count = matching.clone().count();
                if count == 0 {
                    ui.label(
                        RichText::new(tr!(none_captured_yet_for_this_view))
                            .size(11.0)
                            .color(theme.text_faint),
                    );
                } else {
                    egui::ComboBox::from_id_salt(("snapshot_open", host_id))
                        .selected_text(tr!(open_saved_snapshot))
                        .width(205.0)
                        .show_ui(ui, |ui| {
                            for meta in matching {
                                let label = snapshot_label(meta, resource);
                                if ui.selectable_label(false, label).clicked() {
                                    action = SnapshotStripAction::Open {
                                        snapshot_id: meta.id.clone(),
                                        resource,
                                    };
                                }
                            }
                        });
                    if ui.link(format!(tr!(history_count), count)).clicked() {
                        action = SnapshotStripAction::History(resource);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_pill_button(
                        ui,
                        ui.scope_id().with("strip_changes_btn"),
                        IconKind::Diff,
                        tr!(compare),
                        false,
                        PillStyle::Subtle,
                        theme,
                    )
                    .clicked()
                    {
                        action = SnapshotStripAction::OpenChanges(resource);
                    }
                    if icon_pill_button(
                        ui,
                        ui.scope_id().with("strip_save_btn"),
                        IconKind::Plus,
                        tr!(save_snapshot),
                        false,
                        PillStyle::Primary,
                        theme,
                    )
                    .on_hover_text(tr!(save_snapshot_cmd_s))
                    .clicked()
                    {
                        action = SnapshotStripAction::OpenSaveModal(resource.scope());
                    }
                });
            });
        });

    action
}

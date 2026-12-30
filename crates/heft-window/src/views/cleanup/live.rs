use super::*;
use crate::state::{CleanupTree, ViewPanel};
use heft_core::Resource;
use heft_core::cleanable::CleanableFinding;
use heft_core::tree::{VirtualNodeKind, VirtualTree};
use heft_ui::action_text;
use heft_ui::visualization::{TreeRenderer, TreeView, Unused, address_key};
use std::sync::Arc;

impl CleanupView<'_> {
    pub(super) fn live(&self, ui: &mut Ui, pane: &mut PaneState, theme: &Theme) -> CleanupAction {
        let scan = &self.host.scan;
        let Some((dimension, mark)) = self.lenses.cleanup_lens() else {
            dim_note(ui, tr!(cleanup_no_lens), theme);
            return CleanupAction::None;
        };
        let Some(disk) = scan.live_disk() else {
            if scan.running() {
                dim_note(ui, tr!(scanning), theme);
            } else {
                dim_note(ui, tr!(no_cleanables_detected_yet_run_a_disk_scan), theme);
                ui.label(collapse_home(self.folder, &self.lenses.home));
                if ui.button(tr!(scan_this_folder)).clicked() {
                    return CleanupAction::Scan;
                }
            }
            return CleanupAction::None;
        };
        let findings = scan.cleanables();
        if scan.checking_cleanup() {
            dim_note(ui, tr!(cleanup_checking), theme);
            return CleanupAction::None;
        }
        let dimension = &dimension.dimension;
        let tree = match &pane.cleanup_tree {
            Some(tree) if tree.current(disk, scan.audit()) => tree.clone(),
            _ => {
                let tree = Arc::new(CleanupTree::new(
                    disk,
                    scan.audit(),
                    findings,
                    dimension,
                    mark,
                ));
                pane.cleanup_tree = Some(tree.clone());
                tree
            }
        };
        let mut action = CleanupAction::None;
        pane.view_bar(ui, Resource::Disk, theme, |ui, _| {
            ui.label(dimension);
            let color = theme.key_color(mark, 0);
            badge(ui, mark, with_alpha(color, 0.32), theme.text);
            ui.separator();
            let total = tree.marked_bytes;
            ui.label(format!(
                tr!(cleanup_total_fmt),
                findings.len(),
                format_bytes(total)
            ));
            ui.label(
                RichText::new(format!(
                    tr!(cleanup_safe_fmt),
                    tree.safe_count,
                    format_bytes(tree.safe_bytes)
                ))
                .color(theme.ok),
            );
            if self.host.removing {
                ui.spinner();
                ui.label(tr!(cleanup_running));
            } else if self.is_local && tree.safe_count > 0 {
                let id = ui.scope_id().with("trash_safe");
                if pill_button(ui, id, tr!(trash_safe), false, PillStyle::Primary, theme).clicked()
                {
                    action = CleanupAction::TrashSafe;
                }
            }
        });
        let chart = &tree.chart;
        let mut hovered = None;
        pane.show_views(ui, Resource::Disk, theme, |ui, pane, panel, _| {
            let renderer = match panel {
                ViewPanel::Tree => {
                    card(ui, theme, |ui| {
                        ui.set_min_size(ui.available_size());
                        let root = &chart.nodes[chart.root];
                        let folder = collapse_home(&disk.root_path, &self.lenses.home);
                        summary_row(ui, &folder, theme.text, |ui| {
                            size_label(ui, root.size, theme)
                        });
                        ui.separator();
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            self.rows(ui, chart, &mut hovered, &mut action, theme);
                        });
                    });
                    return;
                }
                ViewPanel::Sunburst => TreeRenderer::Sunburst(&mut pane.sunburst_anim, hovered),
                ViewPanel::Treemap => TreeRenderer::Treemap(&mut pane.treemap_anim),
                _ => return,
            };
            let touched = TreeView {
                vtree: chart,
                tree_version: tree.version,
                focus_vid: chart.root,
                can_go_up: false,
                selected_vid: None,
                unused: Unused::Hidden,
                is_scanning: false,
                takes_keys: false,
                change_shares: None,
            }
            .show(ui, renderer, theme);
            if let Some(id) = touched.clicked_vid
                && let Some(node) = chart.get(id)
                && id != chart.root
                && !matches!(node.kind, VirtualNodeKind::DimensionBucket { .. })
            {
                action = CleanupAction::Browse(node.address.clone());
            }
        });
        action
    }

    fn rows(
        &self,
        ui: &mut Ui,
        chart: &VirtualTree,
        hovered: &mut Option<u64>,
        action: &mut CleanupAction,
        theme: &Theme,
    ) {
        let findings = self.host.scan.cleanables();
        if findings.is_empty() {
            dim_note(ui, tr!(no_cleanables_found), theme);
        }
        for node in chart
            .nodes
            .iter()
            .filter(|node| node.parent == Some(chart.root))
        {
            if !matches!(node.kind, VirtualNodeKind::DimensionBucket { .. }) {
                summary_row(ui, &node.label, theme.text_dim, |ui| {
                    size_label(ui, node.size, theme)
                });
                continue;
            }
            let color = theme.key_color(&node.color_key, 0);
            let title = format!(
                "{} ({}) · {}",
                node.label,
                findings.len(),
                format_bytes(node.size)
            );
            egui::CollapsingHeader::new(RichText::new(title).strong().color(color))
                .id_salt(&node.address)
                .default_open(true)
                .show(ui, |ui| {
                    for item in findings {
                        let response = ui.scope(|ui| self.candidate(ui, item, action, theme));
                        if response.response.contains_pointer() {
                            *hovered = Some(address_key(&item.path));
                        }
                    }
                });
            if chart.children_of(chart.root).len() > 1 {
                ui.separator();
                dim_note(ui, tr!(other_data), theme);
            }
        }
    }

    fn candidate(
        &self,
        ui: &mut Ui,
        item: &CleanableFinding,
        action: &mut CleanupAction,
        theme: &Theme,
    ) {
        let controls = |ui: &mut Ui| {
            let reason = action_text::safety(&item.safety);
            if reason.is_none()
                && self
                    .host
                    .scan
                    .live_disk()
                    .and_then(|disk| CleanupTree::safe_identity(disk, item))
                    .is_none()
            {
                size_label(ui, item.bytes, theme);
                badge(
                    ui,
                    tr!(rescan_required),
                    with_alpha(theme.warn, 0.2),
                    theme.warn,
                );
                return;
            }
            let only = std::iter::once((item.path.clone(), item.bytes));
            if let Some(chosen) = self.collect_button(ui, only, |ui| ui.small_button(tr!(collect)))
            {
                *action = chosen;
            }
            size_label(ui, item.bytes, theme);
            if let Some(reason) = reason {
                let label = if item.safety.is_protected() {
                    tr!(protected)
                } else {
                    tr!(caution)
                };
                badge(ui, label, with_alpha(theme.warn, 0.2), theme.warn).on_hover_text(reason);
            } else {
                badge(ui, tr!(safe), with_alpha(theme.ok, 0.15), theme.ok)
                    .on_hover_text(format!("{} · {}", item.category, item.description));
            }
        };
        if ui.available_width() < 270. {
            let name = collapse_home(&item.path, &self.lenses.home);
            ui.add(Label::new(name).truncate())
                .on_hover_text(&item.path);
            ui.horizontal_wrapped(controls);
        } else {
            self.path_row(ui, 0., &item.path, theme.text, theme, controls);
        }
    }
}

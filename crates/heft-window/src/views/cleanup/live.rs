use super::*;
use crate::state::{CleanupTree, ViewPanel};
use heft_core::Resource;
use heft_core::cleanable::CleanableFinding;
use heft_core::tree::VirtualNodeKind;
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
                    mark,
                    &mut pane.cleanup_folders,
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
                ViewPanel::Table => {
                    card(ui, theme, |ui| {
                        ui.set_min_size(ui.available_size());
                        let root = &chart.nodes[chart.root];
                        let folder = collapse_home(&disk.root_path, &self.lenses.home);
                        summary_row(ui, &folder, theme.text, |ui| {
                            size_label(ui, root.size, theme)
                        });
                        ui.separator();
                        if findings.is_empty() {
                            dim_note(ui, tr!(no_cleanables_found), theme);
                        }
                        hovered = self.rows(ui, pane, &tree, &mut action, theme);
                    });
                    return;
                }
                ViewPanel::Sunburst => TreeRenderer::Sunburst(&mut pane.sunburst_anim, hovered),
                ViewPanel::Treemap => TreeRenderer::Treemap(&mut pane.treemap_anim),
                ViewPanel::Sankey => TreeRenderer::Sankey(&mut pane.sankey_anim, hovered),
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
                && matches!(
                    node.kind,
                    VirtualNodeKind::Directory { .. } | VirtualNodeKind::File { .. }
                )
            {
                action = CleanupAction::Browse(node.address.clone());
            }
        });
        action
    }

    fn rows(
        &self,
        ui: &mut Ui,
        pane: &mut PaneState,
        tree: &CleanupTree,
        action: &mut CleanupAction,
        theme: &Theme,
    ) -> Option<u64> {
        let mut hovered = None;
        let narrow = ui.available_width() < 305.;
        let height = if narrow {
            2. * ROW_HEIGHT + ui.spacing().item_spacing.y
        } else {
            ROW_HEIGHT
        };
        egui::ScrollArea::vertical().show_rows(ui, height, tree.rows.len(), |ui, range| {
            for &(id, depth) in &tree.rows[range] {
                let node = &tree.chart.nodes[id];
                let item = tree
                    .candidates
                    .get(&id)
                    .map(|&index| &self.host.scan.cleanables()[index]);
                let color = if item.is_some() {
                    theme.key_color(&node.color_key, 0)
                } else {
                    theme.text
                };
                let mut name = |ui: &mut Ui| {
                    ui.add_space((depth as f32 * GROUP_INDENT).min(ui.available_width() * 0.35));
                    if matches!(node.kind, VirtualNodeKind::Directory { .. }) {
                        let open = pane
                            .cleanup_folders
                            .get(&node.address)
                            .copied()
                            .unwrap_or_default();
                        let arrow = if open { "▼" } else { "▶" };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(arrow).size(10.).color(theme.text_dim),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            pane.cleanup_folders.insert(node.address.clone(), !open);
                            pane.cleanup_tree = None;
                        }
                    } else {
                        ui.add_space(18.);
                    }
                    let label = RichText::new(&node.label).size(13.).color(color);
                    ui.add(Label::new(label).truncate())
                        .on_hover_text(&node.address);
                };
                let mut controls = |ui: &mut Ui| {
                    if let Some(item) = item {
                        self.candidate(ui, item, action, theme);
                    } else {
                        size_label(ui, node.size, theme);
                    }
                };
                let row = ui.scope(|ui| {
                    if narrow {
                        ui.horizontal(|ui| {
                            ui.set_min_height(ROW_HEIGHT);
                            name(ui);
                        });
                        ui.horizontal(|ui| {
                            ui.set_min_height(ROW_HEIGHT);
                            ui.with_layout(Layout::right_to_left(Align::Center), controls);
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.set_min_height(ROW_HEIGHT);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                controls(ui);
                                ui.with_layout(Layout::left_to_right(Align::Center), name);
                            });
                        });
                    }
                });
                if row.response.contains_pointer() {
                    hovered = Some(address_key(&node.address));
                }
            }
        });
        hovered
    }

    fn candidate(
        &self,
        ui: &mut Ui,
        item: &CleanableFinding,
        action: &mut CleanupAction,
        theme: &Theme,
    ) {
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
        if let Some(chosen) = self.collect_button(ui, only, |ui| ui.small_button(tr!(collect))) {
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
    }
}

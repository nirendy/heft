use super::{TreeInteraction, TreeView};
use crate::{Theme, tr};
use egui::{Key, RichText, Ui};
use heft_core::tree::{VirtualNodeId, VirtualTree};
use std::collections::HashSet;

pub struct Explorer<'a> {
    pub source: ExplorerSource,
    pub sort: &'a mut ExplorerSort,
    pub expanded: &'a HashSet<String>,
    pub search: &'a str,
    pub rows: &'a mut Vec<ExplorerRow>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ExplorerSource {
    Disk,
    Changes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExplorerSort {
    SizeDesc,
    NameAsc,
    ItemsDesc,
}

pub struct ExplorerRow {
    pub vid: VirtualNodeId,
    pub parent_vid: Option<VirtualNodeId>,
    pub depth: usize,
    pub expandable: bool,
    pub expanded: bool,
    pub parent_size: u64,
}

impl Explorer<'_> {
    const LIMIT: usize = 4000;
    pub(super) fn show(
        mut self,
        ui: &mut Ui,
        view: TreeView<'_>,
        theme: &Theme,
    ) -> TreeInteraction {
        self.sort_controls(ui, theme);
        self.rows.clear();
        self.visit(
            view.vtree,
            view.focus_vid,
            0,
            &self.search.trim().to_lowercase(),
        );
        if self.rows.len() > Self::LIMIT {
            self.rows.truncate(Self::LIMIT);
            ui.label(format!(tr!(explorer_limit), Self::LIMIT));
        }
        let mut interaction = TreeInteraction::default();
        if !ui.ctx().egui_wants_keyboard_input() && !self.rows.is_empty() {
            interaction.focused_vid = ui.input(|input| {
                let down = input.key_pressed(Key::ArrowDown) || input.key_pressed(Key::J);
                let up = input.key_pressed(Key::ArrowUp) || input.key_pressed(Key::K);
                if !down && !up {
                    return None;
                }
                let index = self
                    .rows
                    .iter()
                    .position(|row| Some(row.vid) == view.selected_vid)
                    .unwrap_or(0);
                let next = if down {
                    (index + 1).min(self.rows.len() - 1)
                } else {
                    index.saturating_sub(1)
                };
                Some(self.rows[next].vid)
            });
        }
        interaction
    }

    fn sort_controls(&mut self, ui: &mut Ui, theme: &Theme) {
        let size = match self.source {
            ExplorerSource::Disk => tr!(size),
            ExplorerSource::Changes => tr!(delta),
        };
        ui.label(RichText::new(tr!(sort)).size(11.5).color(theme.text_dim));
        for (value, label) in [
            (ExplorerSort::SizeDesc, size),
            (ExplorerSort::NameAsc, tr!(name)),
            (ExplorerSort::ItemsDesc, tr!(items)),
        ] {
            ui.selectable_value(self.sort, value, label);
        }
    }

    fn visit(&mut self, tree: &VirtualTree, parent: VirtualNodeId, depth: usize, query: &str) {
        let disk = self.source == ExplorerSource::Disk;
        let source = tree.children_of(parent);
        let mut children = if *self.sort == ExplorerSort::SizeDesc && query.is_empty() {
            source[..source.len().min(Self::LIMIT + 1 - self.rows.len())].to_vec()
        } else {
            source.to_vec()
        };
        match self.sort {
            ExplorerSort::SizeDesc => {
                children.sort_by_key(|&id| std::cmp::Reverse(tree.nodes[id].size))
            }
            ExplorerSort::ItemsDesc => {
                children.sort_by_key(|&id| std::cmp::Reverse(tree.nodes[id].item_count))
            }
            ExplorerSort::NameAsc if disk => {
                children.sort_by(|&a, &b| tree.nodes[a].label.cmp(&tree.nodes[b].label))
            }
            ExplorerSort::NameAsc => {
                children.sort_by_cached_key(|&id| tree.nodes[id].label.to_lowercase())
            }
        }
        let parent_size = tree.nodes[parent].size.max(1);
        for vid in children {
            if self.rows.len() > Self::LIMIT {
                break;
            }
            let node = &tree.nodes[vid];
            let expandable = !node.children.is_empty() || (disk && node.has_more_children);
            let expanded = expandable && self.expanded.contains(&node.address);
            if !(query.is_empty()
                || (disk && expanded)
                || node.label.to_lowercase().contains(query)
                || (!disk && node.address.to_lowercase().contains(query)))
            {
                continue;
            }
            self.rows.push(ExplorerRow {
                vid,
                parent_vid: (depth > 0).then_some(parent),
                depth,
                expandable,
                expanded,
                parent_size,
            });
            if expanded && self.rows.len() <= Self::LIMIT {
                self.visit(tree, vid, depth + 1, query);
            }
        }
    }
}

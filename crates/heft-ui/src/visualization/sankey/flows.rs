use super::super::{FREE_KEY, SiblingOrder, TreeView, Unused, address_key, group_key, node_color};
use crate::theme::{Theme, lerp_color};
use crate::tr;
use egui::Color32;
use heft_core::tree::VirtualNodeId;
use std::cmp::Reverse;

const MOST_TINY_AT_ROOT: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FlowKind {
    Node(VirtualNodeId),
    Folded { count: usize },
    Unlisted,
    Unused,
}

#[derive(Clone, Debug)]
pub(super) struct Flow {
    pub key: u64,
    pub parent: usize,
    pub kind: FlowKind,
    pub amount: f64,
    pub size: u64,
    pub color: Color32,
    pub label: String,
    pub path_hint: Option<String>,
}

impl Flow {
    pub fn detail(&self, unused: Unused) -> Option<String> {
        match self.kind {
            FlowKind::Node(_) => self.path_hint.clone(),
            FlowKind::Folded { count } => Some(format!(
                tr!(smaller_items_folded_together_fmt),
                count = count
            )),
            FlowKind::Unlisted => Some(tr!(not_listed_hint).to_owned()),
            FlowKind::Unused => {
                matches!(unused, Unused::Disk(_)).then(|| tr!(available_volume_space).to_owned())
            }
        }
    }
}

pub(super) fn flows(
    input: &TreeView<'_>,
    most_columns: usize,
    least_amount: f64,
    previous: &[u64],
    theme: &Theme,
) -> Vec<Vec<Flow>> {
    let vtree = input.vtree;
    let Some(focus) = vtree.get(input.focus_vid) else {
        return Vec::new();
    };
    let order = SiblingOrder::new(previous);
    let root = Flow {
        key: address_key(&focus.address),
        parent: 0,
        kind: FlowKind::Node(input.focus_vid),
        amount: focus.size as f64,
        size: focus.size,
        color: match input.change_shares {
            Some(_) => node_color(theme, focus, 0, input.change_shares),
            None => theme.neutral,
        },
        label: focus.label.clone(),
        path_hint: focus.path_hint.clone(),
    };
    let mut columns = vec![vec![root]];
    while columns.len() < most_columns {
        let depth = columns.len() - 1;
        let mut next = Vec::new();
        for (index, parent) in columns[depth].iter().enumerate() {
            let is_root = depth == 0;
            let FlowKind::Node(id) = parent.kind else {
                continue;
            };
            if parent.size == 0 || (!is_root && parent.amount < least_amount) {
                continue;
            }
            let mut children: Vec<VirtualNodeId> = vtree
                .children_of(id)
                .iter()
                .copied()
                .filter(|&child| vtree.nodes[child].size > 0)
                .collect();
            children.sort_by_key(|&child| Reverse(vtree.nodes[child].size));
            let sum = |ids: &[VirtualNodeId]| -> u64 {
                ids.iter().map(|&child| vtree.nodes[child].size).sum()
            };
            let listed = sum(&children);
            let share = parent.amount / listed.max(parent.size) as f64;
            let mut shown = children
                .partition_point(|&child| vtree.nodes[child].size as f64 * share >= least_amount);
            if is_root {
                shown = shown.max(MOST_TINY_AT_ROOT.min(children.len()));
            }
            let mut folded = children.split_off(shown);
            let selected = folded.iter().position(|&id| Some(id) == input.selected_vid);
            children.extend(selected.map(|at| folded.remove(at)));
            if children.is_empty() {
                continue;
            }
            if folded.len() == 1 {
                children.append(&mut folded);
            }
            order.restore(vtree, &mut children);

            let address = &vtree.nodes[id].address;
            for child in children {
                let node = &vtree.nodes[child];
                next.push(Flow {
                    key: address_key(&node.address),
                    parent: index,
                    kind: FlowKind::Node(child),
                    amount: node.size as f64 * share,
                    size: node.size,
                    color: node_color(theme, node, depth, input.change_shares),
                    label: node.label.clone(),
                    path_hint: node.path_hint.clone(),
                });
            }
            let mut remainder = |key, kind, size: u64, label| {
                if size > 0 {
                    next.push(Flow {
                        key,
                        parent: index,
                        kind,
                        amount: size as f64 * share,
                        size,
                        color: theme.aggregate_color(),
                        label,
                        path_hint: None,
                    });
                }
            };
            let count = folded.len();
            remainder(
                group_key(address),
                FlowKind::Folded { count },
                sum(&folded),
                format!(tr!(smaller_items_fmt), count),
            );
            remainder(
                address_key(&format!("{address} unlisted")),
                FlowKind::Unlisted,
                parent.size.saturating_sub(listed),
                tr!(not_listed).to_owned(),
            );
        }
        let unused = input.unused.amount();
        if depth == 0 && unused > 0 {
            next.push(Flow {
                key: FREE_KEY,
                parent: 0,
                kind: FlowKind::Unused,
                amount: unused as f64,
                size: unused,
                color: lerp_color(theme.bg_top, theme.text_faint, 0.30),
                label: input.unused.label().to_owned(),
                path_hint: None,
            });
        }
        if next.is_empty() {
            break;
        }
        columns.push(next);
    }
    columns
}

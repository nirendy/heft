use super::{BrowseColumn, BrowseState, is_folder};
use heft_application::{BrowseReply, BrowseRow, Change};
use heft_core::listing::ListError;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DiskLayout {
    List,
    Tree,
}

#[derive(Default)]
pub(super) struct Branch {
    folder: String,
    ticket: Option<u64>,
    changes: HashMap<String, Change>,
    rows: Vec<BrowseRow>,
    shown: Vec<usize>,
    loaded: bool,
    visible: bool,
    failed: bool,
}

#[derive(Clone, Copy)]
pub(super) struct RowIndex {
    branch: Option<usize>,
    index: usize,
    depth: usize,
    context_only: bool,
}

#[derive(Clone, Copy)]
pub struct BrowseRows<'a> {
    browse: &'a BrowseState,
    layout: DiskLayout,
}

impl<'a> BrowseRows<'a> {
    fn tree(self) -> Option<&'a [RowIndex]> {
        (self.layout == DiskLayout::Tree && !self.browse.tree.is_empty())
            .then_some(&self.browse.tree)
    }

    pub fn len(self) -> usize {
        self.tree().map_or(self.browse.len(), <[_]>::len)
    }

    pub fn row(self, i: usize) -> &'a BrowseRow {
        let Some(tree) = self.tree() else {
            return &self.browse.rows[self.browse.list()[i]];
        };
        let row = tree[i];
        let rows = row
            .branch
            .map_or(&self.browse.rows, |b| &self.browse.expanded[b].rows);
        &rows[row.index]
    }

    pub fn depth(self, i: usize) -> usize {
        self.tree().map_or(0, |tree| tree[i].depth)
    }

    pub fn expanded(self, i: usize) -> Option<bool> {
        let row = self.row(i);
        (self.layout == DiskLayout::Tree && !self.browse.gather && is_folder(row))
            .then(|| self.browse.expanded.iter().any(|b| b.folder == row.key()))
    }

    pub fn failed(self, i: usize) -> bool {
        self.browse
            .expanded
            .iter()
            .any(|b| b.failed && b.folder == self.row(i).key())
    }

    pub fn items(self) -> impl Iterator<Item = &'a BrowseRow> {
        (0..self.len()).map(move |i| self.row(i))
    }

    pub(super) fn bulk_keys(self, indices: impl Iterator<Item = usize>) -> BTreeSet<String> {
        let tree = self.tree();
        indices
            .filter(|&i| tree.is_none_or(|rows| !rows[i].context_only))
            .map(|i| self.row(i).key().to_owned())
            .collect()
    }

    pub fn position(self, key: &str) -> Option<usize> {
        self.items().position(|row| row.key() == key)
    }
}

impl BrowseState {
    pub fn shown_roots(&self) -> impl Iterator<Item = &BrowseRow> {
        let tree = self.layout(DiskLayout::Tree);
        (0..tree.len())
            .filter(move |&i| tree.depth(i) == 0)
            .map(move |i| tree.row(i))
    }

    pub fn change(&self, row: &BrowseRow) -> Option<Change> {
        let changes = &self.comparison.as_ref()?.changes;
        changes
            .get(row.key())
            .or_else(|| self.expanded.iter().find_map(|b| b.changes.get(row.key())))
            .copied()
    }

    pub fn layout(&self, layout: DiskLayout) -> BrowseRows<'_> {
        BrowseRows {
            browse: self,
            layout,
        }
    }

    pub fn scroll_target(&mut self, layout: DiskLayout) -> Option<usize> {
        if self.layout(layout).len() == 0
            || !std::mem::take(&mut self.scroll_to_cursor[layout as usize])
        {
            return None;
        }
        let rows = self.layout(layout);
        self.cursor
            .as_deref()
            .map_or(Some(0), |key| rows.position(key))
    }

    pub fn toggle_folder(&mut self, folder: String) {
        if self.expanded.iter().any(|b| b.folder == folder) {
            let below = format!("{folder}/");
            self.expanded
                .retain(|b| b.folder != folder && !b.folder.starts_with(&below));
        } else {
            self.expanded.push(Branch {
                folder,
                ..Default::default()
            });
        }
        self.rebuild_tree();
        self.retain_selection();
    }

    pub(super) fn next_branch(&mut self) -> Option<String> {
        if self.expanded.iter().any(|b| b.ticket.is_some()) {
            return None;
        }
        let branch = self.expanded.iter_mut().find(|b| b.visible && !b.loaded)?;
        self.ticket += 1;
        branch.ticket = Some(self.ticket);
        Some(branch.folder.clone())
    }

    pub(super) fn pending_branches(&self) -> bool {
        self.expanded.iter().any(|b| b.visible && !b.loaded)
    }

    pub(super) fn refresh_branches(&mut self) {
        for branch in &mut self.expanded {
            branch.ticket = None;
            branch.loaded = false;
        }
    }

    pub fn clear_branches(&mut self) {
        self.expanded.clear();
        self.tree.clear();
    }

    pub(super) fn receive_branch(&mut self, ticket: u64, reply: Result<BrowseReply, ListError>) {
        let Some(index) = self.expanded.iter().position(|b| b.ticket == Some(ticket)) else {
            return;
        };
        if let Some(asked) = &mut self.asked {
            asked.answered();
        }
        let branch = &mut self.expanded[index];
        branch.ticket = None;
        branch.loaded = true;
        branch.failed = reply.is_err();
        if let Ok(reply) = reply {
            branch.rows = reply.rows;
            branch.changes = reply.comparison.map(|c| c.changes).unwrap_or_default();
        } else {
            branch.shown.clear();
            branch.rows.clear();
            branch.changes.clear();
        }
        self.expanded[index].shown = self.sorted(&self.expanded[index].rows);
        self.rebuild_tree();
        self.retain_selection();
    }

    pub(super) fn retain_selection(&mut self) {
        if self.selected.is_empty() {
            return;
        }
        let present: BTreeSet<_> = self
            .layout(DiskLayout::Tree)
            .items()
            .filter(|row| self.selected.contains(row.key()))
            .map(|row| row.key().to_owned())
            .collect();
        self.selected = present;
    }

    pub fn arrange(&mut self) {
        self.roots = self.sorted(&self.rows);
        for i in 0..self.expanded.len() {
            self.expanded[i].shown = self.sorted(&self.expanded[i].rows);
        }
        self.filter();
    }

    pub fn filter(&mut self) {
        let query = self.query.trim().to_lowercase();
        self.filtered = (!query.is_empty()).then(|| {
            self.roots
                .iter()
                .copied()
                .filter(|&i| self.rows[i].name().to_lowercase().contains(&query))
                .collect()
        });
        self.rebuild_tree();
    }

    fn rebuild_tree(&mut self) {
        self.refusal = None;
        self.tree.clear();
        if self.expanded.is_empty() {
            return;
        }
        let mut stack: Vec<_> = self
            .roots
            .iter()
            .rev()
            .map(|&index| RowIndex {
                branch: None,
                index,
                depth: 0,
                context_only: false,
            })
            .collect();
        let branches: HashMap<_, _> = self
            .expanded
            .iter()
            .enumerate()
            .map(|(i, b)| (b.folder.as_str(), i))
            .collect();
        let mut visible = vec![false; self.expanded.len()];
        let query = self.query.trim().to_lowercase();
        let mut ancestors = Vec::new();
        let mut included = 0;
        while let Some(mut row) = stack.pop() {
            let rows = row.branch.map_or(&self.rows, |b| &self.expanded[b].rows);
            let item = &rows[row.index];
            ancestors.truncate(row.depth);
            included = included.min(row.depth);
            row.context_only = !query.is_empty() && !item.name().to_lowercase().contains(&query);
            if !row.context_only {
                self.tree.extend_from_slice(&ancestors[included..]);
                self.tree.push(row);
                included = row.depth + 1;
            }
            if is_folder(item)
                && let Some(&b) = branches.get(item.key())
                && !visible[b]
            {
                visible[b] = true;
                ancestors.push(row);
                let children = &self.expanded[b].shown;
                stack.extend(children.iter().rev().map(|&index| RowIndex {
                    branch: Some(b),
                    index,
                    depth: row.depth + 1,
                    context_only: false,
                }));
            }
        }
        for (branch, visible) in self.expanded.iter_mut().zip(visible) {
            branch.visible = visible;
        }
    }

    fn sorted(&self, rows: &[BrowseRow]) -> Vec<usize> {
        let (column, descending) = self.sort;
        let is_hidden = |row: &BrowseRow| row.item().is_some_and(|item| item.entry.is_hidden());
        let mut shown: Vec<usize> = (0..rows.len())
            .filter(|&i| self.show_hidden || !is_hidden(&rows[i]))
            .collect();
        let dimension = match column {
            BrowseColumn::Lens(index) => self.lens_columns.get(index).map(String::as_str),
            _ => None,
        };
        let is_measured = |row: &BrowseRow| is_folder(row) && row.bytes().is_some();
        let unknown = if rows.iter().any(is_measured) {
            0
        } else {
            u64::MAX
        };
        let size_rank = |row: &BrowseRow| {
            let unknown = if is_folder(row) { unknown } else { 0 };
            row.bytes().unwrap_or(unknown)
        };
        let moved = |row: &BrowseRow| self.change(row).map(Change::magnitude);
        let names: Vec<String> = rows.iter().map(|row| row.name().to_lowercase()).collect();
        shown.sort_by(|&a, &b| {
            let (left, right) = (&rows[a], &rows[b]);
            let mark = |i: usize| dimension.and_then(|name| rows[i].mark(name));
            let order = match column {
                BrowseColumn::Name => names[a].cmp(&names[b]),
                BrowseColumn::Size => size_rank(left).cmp(&size_rank(right)),
                BrowseColumn::Change => moved(left).cmp(&moved(right)),
                BrowseColumn::Modified => left.modified().cmp(&right.modified()),
                BrowseColumn::Lens(_) => match (mark(a), mark(b)) {
                    (Some(left), Some(right)) => left.cmp(right),
                    (None, None) => Ordering::Equal,
                    (left, _) if left.is_none() != descending => Ordering::Greater,
                    _ => Ordering::Less,
                },
            };
            let order = if descending { order.reverse() } else { order };
            order.then_with(|| names[a].cmp(&names[b]))
        });
        shown
    }
}

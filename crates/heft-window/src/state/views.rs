use super::{DiskViewMode, PaneState, ViewPanel};
use ViewPanel::*;
use heft_core::Resource;
use heft_lenses::{LensViewDef, ProcessGrouping};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedViews")]
pub struct Views {
    order: Vec<ViewPanel>,
    weights: Vec<f32>,
    hidden: Vec<ViewPanel>,
    grouping: ProcessGrouping,
}

impl PaneState {
    pub fn apply_saved_view(&mut self, view: &LensViewDef) {
        self.route = view.route.clone();
        self.active_saved_view = Some(view.name.clone());
        self.process_group = None;
        self.process_parents.clear();
        self.reveal_selected_process();
    }

    pub fn process_grouping(&self, resource: Resource) -> ProcessGrouping {
        self.layouts
            .get(&resource)
            .map_or_else(ProcessGrouping::default, |views| views.grouping)
    }

    pub fn group_processes(&mut self, resource: Resource, grouping: ProcessGrouping) {
        let mut views = self.views(resource);
        views.grouping = grouping;
        self.layouts.insert(resource, views);
        self.regroup();
    }

    pub fn views(&self, resource: Resource) -> Views {
        self.layouts.get(&resource).cloned().unwrap_or_else(|| {
            if resource == Resource::Disk {
                Views::new(self.default_disk_view)
            } else {
                Views::single(Table)
            }
        })
    }
}

impl Views {
    fn single(panel: ViewPanel) -> Self {
        Self {
            order: vec![panel],
            weights: vec![1.],
            hidden: Vec::new(),
            grouping: ProcessGrouping::default(),
        }
    }

    pub(super) fn new(mode: DiskViewMode) -> Self {
        let mut views = Self::single(Table);
        match mode {
            DiskViewMode::Tree => (),
            DiskViewMode::Treemap => views.toggle(Treemap),
            DiskViewMode::Sunburst => views.toggle(Sunburst),
            DiskViewMode::Sankey => views.toggle(Sankey),
        }
        views
    }

    pub fn is_valid(&self) -> bool {
        self.weights.iter().all(|w| (0.01..=10.).contains(w))
            && self
                .order
                .iter()
                .enumerate()
                .all(|(i, panel)| !self.order[..i].contains(panel))
            && self.visible().next().is_some()
    }

    pub fn visible(&self) -> impl Iterator<Item = ViewPanel> + '_ {
        self.order
            .iter()
            .copied()
            .filter(|p| !self.hidden.contains(p))
    }

    pub fn contains(&self, panel: ViewPanel) -> bool {
        self.order.contains(&panel) && !self.hidden.contains(&panel)
    }

    pub fn sole(&self, panel: ViewPanel) -> bool {
        self.visible().eq([panel])
    }

    pub fn toggle(&mut self, panel: ViewPanel) {
        if self.hidden.contains(&panel) {
            self.hidden.retain(|p| *p != panel);
        } else if !self.order.contains(&panel) {
            self.order.push(panel);
            self.weights.push(1.);
        } else if !self.sole(panel) {
            self.hidden.push(panel);
        }
    }

    pub fn toggle_split(&mut self) {
        let panel = if self.sole(Table) {
            self.hidden
                .iter()
                .rev()
                .find(|p| matches!(p, Treemap | Sunburst | Sankey))
                .copied()
                .unwrap_or(Treemap)
        } else {
            Table
        };
        self.toggle(panel);
    }

    pub fn cycle_disk(&mut self) {
        let current = self.visible().next().unwrap();
        if self.sole(current) {
            let next = match current {
                Table => Sunburst,
                Sunburst => Treemap,
                Treemap => Sankey,
                Sankey => Table,
            };
            self.toggle(next);
            self.toggle(current);
        }
    }

    fn index(&self, panel: ViewPanel) -> usize {
        self.order.iter().position(|p| *p == panel).unwrap()
    }

    pub fn move_to(&mut self, from: ViewPanel, to: ViewPanel) {
        let (i, j) = (self.index(from), self.index(to));
        let weight = self.weights.remove(i);
        self.weights.insert(j, weight);
        self.order.remove(i);
        self.order.insert(j, from);
    }

    pub fn weight(&self, panel: ViewPanel) -> f32 {
        self.weights[self.index(panel)]
    }

    pub fn resize(&mut self, left: ViewPanel, right: ViewPanel, delta: f32) {
        let (left, right) = (self.index(left), self.index(right));
        let delta = delta.clamp(
            (0.02 - self.weights[left]).min(0.),
            (self.weights[right] - 0.02).max(0.),
        );
        self.weights[left] += delta;
        self.weights[right] -= delta;
    }
}

#[derive(Deserialize)]
struct SavedViews {
    order: Vec<SavedPanel>,
    weights: Vec<f32>,
    #[serde(default)]
    hidden: Vec<SavedPanel>,
    grouping: Option<ProcessGrouping>,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
enum SavedPanel {
    List,
    Tree,
    Apps,
    Groups,
    Sunburst,
    Treemap,
    Sankey,
}

impl SavedPanel {
    fn table_grouping(self) -> Option<ProcessGrouping> {
        match self {
            Self::List => Some(ProcessGrouping::List),
            Self::Tree => Some(ProcessGrouping::Tree),
            Self::Apps => Some(ProcessGrouping::Apps),
            Self::Groups => Some(ProcessGrouping::Name),
            Self::Sunburst | Self::Treemap | Self::Sankey => None,
        }
    }
}

impl From<SavedPanel> for ViewPanel {
    fn from(saved: SavedPanel) -> Self {
        match saved {
            SavedPanel::List | SavedPanel::Tree | SavedPanel::Apps | SavedPanel::Groups => Table,
            SavedPanel::Sunburst => Sunburst,
            SavedPanel::Treemap => Treemap,
            SavedPanel::Sankey => Sankey,
        }
    }
}

impl From<SavedViews> for Views {
    fn from(saved: SavedViews) -> Self {
        if saved.order.len() != saved.weights.len() {
            return Self {
                order: Vec::new(),
                weights: Vec::new(),
                hidden: Vec::new(),
                grouping: ProcessGrouping::default(),
            };
        }
        let is_table = |panel: &SavedPanel| panel.table_grouping().is_some();
        let tables = || saved.order.iter().copied().filter(is_table);
        let shown_table = tables().find(|panel| !saved.hidden.contains(panel));
        let table = shown_table.or_else(|| tables().next());
        let kept = |panel: &SavedPanel| !is_table(panel) || Some(*panel) == table;
        let panels = saved.order.iter().copied().zip(saved.weights);
        let (order, weights) = panels
            .filter(|(panel, _)| kept(panel))
            .map(|(panel, weight)| (ViewPanel::from(panel), weight))
            .unzip();
        let hidden = saved.hidden.iter().copied().filter(kept);
        Self {
            order,
            weights,
            hidden: hidden.map(ViewPanel::from).collect(),
            grouping: saved
                .grouping
                .or_else(|| shown_table.and_then(SavedPanel::table_grouping))
                .unwrap_or(ProcessGrouping::Name),
        }
    }
}

use super::{DiskViewMode, PaneState, ViewPanel};
use ViewPanel::*;
use heft_core::Resource;
use heft_lenses::LensViewDef;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Views {
    order: Vec<ViewPanel>,
    weights: Vec<f32>,
    #[serde(default)]
    hidden: Vec<ViewPanel>,
}

impl PaneState {
    pub fn apply_saved_view(&mut self, view: &LensViewDef) {
        self.route = view.route.clone();
        self.active_saved_view = Some(view.name.clone());
        self.process_group = None;
        if view.resource != Resource::Disk && !self.route.arrange.is_empty() {
            let views = self
                .layouts
                .entry(view.resource)
                .or_insert_with(|| Views::new(DiskViewMode::List));
            if !views.shows_groups() {
                views.toggle(Groups);
                self.active_panel = Some(Groups);
            }
        }
    }

    pub fn views(&self, resource: Resource) -> Views {
        self.layouts.get(&resource).cloned().unwrap_or_else(|| {
            Views::new(if resource == Resource::Disk {
                self.default_disk_view
            } else {
                DiskViewMode::List
            })
        })
    }
}

impl Views {
    pub(super) fn new(mode: DiskViewMode) -> Self {
        let mut views = Self {
            order: vec![List],
            weights: vec![1.],
            hidden: Vec::new(),
        };
        match mode {
            DiskViewMode::List => (),
            DiskViewMode::Tree => views.order[0] = Tree,
            DiskViewMode::Treemap => views.toggle(Treemap),
            DiskViewMode::Sunburst => views.toggle(Sunburst),
        }
        views
    }

    pub fn choices(resource: Resource) -> &'static [ViewPanel] {
        match resource {
            Resource::Disk => &[List, Tree, Treemap, Sunburst],
            _ => &[List, Tree, Apps, Groups, Treemap, Sunburst],
        }
    }

    pub fn valid(&self, resource: Resource) -> bool {
        self.order.len() == self.weights.len()
            && self.weights.iter().all(|w| (0.01..=10.).contains(w))
            && self.order.iter().enumerate().all(|(i, panel)| {
                Self::choices(resource).contains(panel) && !self.order[..i].contains(panel)
            })
            && self.hidden.iter().all(|panel| self.order.contains(panel))
            && self.visible().next().is_some()
    }

    pub fn visible(&self) -> impl Iterator<Item = ViewPanel> + '_ {
        self.order
            .iter()
            .copied()
            .filter(|p| !self.hidden.contains(p))
    }

    pub fn has_table(&self) -> bool {
        self.contains(List) || self.contains(Tree)
    }

    pub fn shows_groups(&self) -> bool {
        self.visible()
            .any(|p| matches!(p, Groups | Treemap | Sunburst))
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
        let panel = if self.sole(List) {
            self.hidden
                .iter()
                .rev()
                .find(|p| matches!(p, Treemap | Sunburst))
                .copied()
                .unwrap_or(Treemap)
        } else {
            List
        };
        self.toggle(panel);
    }

    pub fn cycle_disk(&mut self) {
        let current = self.visible().next().unwrap();
        if self.sole(current) {
            let next = match current {
                List => Sunburst,
                Sunburst => Treemap,
                Treemap => Tree,
                _ => List,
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

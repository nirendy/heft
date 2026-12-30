use super::{DiskViewMode, PaneState, ViewPanel};
use ViewPanel::*;
use egui::{Align, CursorIcon, Key, Layout, Modifiers, Rect, Sense, Ui, UiBuilder, Vec2};
use heft_core::Resource;
use heft_ui::{PillStyle, Theme, pill_button, tr};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Views {
    order: Vec<ViewPanel>,
    weights: Vec<f32>,
    #[serde(default)]
    hidden: Vec<ViewPanel>,
}

impl PaneState {
    pub fn show_views(
        &mut self,
        ui: &mut Ui,
        resource: Resource,
        theme: &Theme,
        mut show: impl FnMut(&mut Ui, &mut Self, ViewPanel, bool),
    ) {
        let mut views = self
            .layouts
            .get(&resource)
            .cloned()
            .unwrap_or_else(|| match resource {
                Resource::Disk => Views::new(self.default_disk_view),
                _ => Views::new(DiskViewMode::List),
            });
        let before = (!self.layouts.contains_key(&resource)).then(|| views.clone());
        if self.takes_keys && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Backslash)) {
            views.toggle(if views.sole(List) { Treemap } else { List });
        }
        views.controls(ui, resource, theme);
        let cycle = self.takes_keys && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::V));
        if cycle && resource == Resource::Disk {
            let current = views.visible().next().unwrap();
            if views.sole(current) {
                let next = match current {
                    List => Sunburst,
                    Sunburst => Treemap,
                    Treemap => Tree,
                    _ => List,
                };
                views.toggle(next);
                views.toggle(current);
            }
        }
        let visible: Vec<_> = views.visible().collect();
        self.focus_visible(&visible, cycle);
        views.panels(ui, &visible, theme, |ui, panel| {
            let listens = self.panel_takes_keys(ui, panel);
            let rect = ui.available_rect_before_wrap();
            show(ui, self, panel, listens);
            if visible.len() > 1 && self.active_panel == Some(panel) {
                ui.painter().hline(
                    rect.x_range(),
                    rect.top(),
                    egui::Stroke::new(2., theme.accent),
                );
            }
        });
        if self.layouts.get(&resource).or(before.as_ref()) != Some(&views) {
            self.layouts.insert(resource, views);
        }
    }
}

impl ViewPanel {
    fn label(self) -> &'static str {
        match self {
            List => tr!(list),
            Tree => tr!(tree),
            Apps => tr!(apps),
            Groups => tr!(groups),
            Treemap => tr!(treemap),
            Sunburst => tr!(sunburst),
        }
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

    fn choices(resource: Resource) -> &'static [ViewPanel] {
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

    fn visible(&self) -> impl Iterator<Item = ViewPanel> + '_ {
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

    fn contains(&self, panel: ViewPanel) -> bool {
        self.order.contains(&panel) && !self.hidden.contains(&panel)
    }

    fn sole(&self, panel: ViewPanel) -> bool {
        self.visible().eq([panel])
    }

    fn toggle(&mut self, panel: ViewPanel) {
        if self.hidden.contains(&panel) {
            self.hidden.retain(|p| *p != panel);
        } else if !self.order.contains(&panel) {
            self.order.push(panel);
            self.weights.push(1.);
        } else if !self.sole(panel) {
            self.hidden.push(panel);
        }
    }

    fn controls(&mut self, ui: &mut Ui, resource: Resource, theme: &Theme) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr!(views));
            let mut clicked = None;
            let mut target = None;
            let mut source = None;
            let choices = Self::choices(resource).iter().copied();
            let off = choices.filter(|p| !self.contains(*p));
            for panel in self.visible().chain(off) {
                let id = ui.scope_id().with(panel);
                let on = self.contains(panel);
                let response = pill_button(ui, id, panel.label(), on, PillStyle::Subtle, theme);
                let response = if on && !self.sole(panel) {
                    let r = response
                        .interact(Sense::drag())
                        .on_hover_text(tr!(move_view));
                    if r.contains_pointer() {
                        target = Some((panel, r.rect));
                    }
                    if r.dragged() || r.drag_stopped() {
                        source = Some((panel, r.drag_stopped()));
                    }
                    r
                } else if on {
                    response
                } else {
                    response.on_hover_text(tr!(show_view))
                };
                if response.clicked() {
                    clicked = Some(panel);
                }
            }
            if let Some(panel) = clicked {
                self.toggle(panel);
            }
            if let Some((from, drop)) = source
                && let Some((to, rect)) = target
                && from != to
            {
                let index = |p| self.order.iter().position(|item| *item == p).unwrap();
                let (i, j) = (index(from), index(to));
                let x = if i < j {
                    rect.right() + 3.
                } else {
                    rect.left() - 3.
                };
                ui.painter()
                    .vline(x, rect.y_range(), egui::Stroke::new(2., theme.accent));
                if drop {
                    let weight = self.weights.remove(i);
                    self.weights.insert(j, weight);
                    self.order.remove(i);
                    self.order.insert(j, from);
                }
            }
        });
    }

    fn panels(
        &mut self,
        ui: &mut Ui,
        visible: &[ViewPanel],
        theme: &Theme,
        mut show: impl FnMut(&mut Ui, ViewPanel),
    ) {
        let n = visible.len() as f32;
        let size = ui.available_size();
        let stacked = size.x < n * 250. && (size.y >= n * 150. || size.y > size.x);
        let axis = usize::from(stacked);
        let gap = 10_f32.min(size[axis] / (2. * n));
        let length = size[axis] - gap * (n - 1.);
        if length < n || size[1 - axis] < 1. {
            return;
        }
        let minimum = (if stacked { 132_f32 } else { 240_f32 }).min(length / n * 0.85);
        let indices: Vec<_> = self
            .order
            .iter()
            .enumerate()
            .filter_map(|(i, p)| visible.contains(p).then_some(i))
            .collect();
        let total: f32 = indices.iter().map(|i| self.weights[*i]).sum();
        let sizes: Vec<_> = indices
            .iter()
            .map(|i| minimum + (length - n * minimum) * self.weights[*i] / total)
            .collect();
        let (area, _) = ui.allocate_exact_size(size, Sense::hover());
        let mut rect = area;
        for (i, &panel) in visible.iter().enumerate() {
            rect.max[axis] = rect.min[axis] + sizes[i];
            let builder = UiBuilder::new()
                .id_salt(panel)
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min));
            let mut child = ui.new_child(builder);
            child.shrink_clip_rect(rect);
            show(&mut child, panel);
            if i + 1 == visible.len() {
                break;
            }
            rect.min[axis] = rect.max[axis];
            rect.max[axis] += gap;
            let cursor = if stacked {
                CursorIcon::ResizeVertical
            } else {
                CursorIcon::ResizeHorizontal
            };
            let r = ui
                .interact(rect, ui.scope_id().with(("divider", i)), Sense::drag())
                .on_hover_and_drag_cursor(cursor);
            let handle = if stacked {
                Vec2::new(32., 3.)
            } else {
                Vec2::new(3., 32.)
            };
            let color = if r.dragged() || r.hovered() {
                theme.accent
            } else {
                theme.stroke
            };
            ui.painter()
                .rect_filled(Rect::from_center_size(rect.center(), handle), 2., color);
            if r.dragged()
                && let Some(pointer) = r.interact_pointer_pos()
            {
                let (left, right) = (indices[i], indices[i + 1]);
                let scale = total / (length - n * minimum);
                let movement = pointer[axis] - rect.center()[axis];
                let delta = (movement * scale).clamp(
                    (0.02 - self.weights[left]).min(0.),
                    (self.weights[right] - 0.02).max(0.),
                );
                self.weights[left] += delta;
                self.weights[right] -= delta;
            }
            rect.min[axis] = rect.max[axis];
        }
    }
}

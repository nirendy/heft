use crate::state::DiskViewMode;
use egui::{Align, Layout, RichText, Sense, Ui, Vec2};
use heft_core::Resource;
use heft_ui::{Theme, tr, with_alpha};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum View {
    List,
    Tree,
    Apps,
    Treemap,
    Sunburst,
}

impl View {
    fn label(self) -> &'static str {
        match self {
            Self::List => tr!(list),
            Self::Tree => tr!(tree),
            Self::Apps => tr!(apps),
            Self::Treemap => tr!(treemap),
            Self::Sunburst => tr!(sunburst),
        }
    }

    pub fn chart(self) -> bool {
        matches!(self, Self::Treemap | Self::Sunburst)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Views {
    order: Vec<View>,
    weights: Vec<f32>,
}

impl Views {
    pub fn list() -> Self {
        Self {
            order: vec![View::List],
            weights: vec![1.],
        }
    }
    pub fn disk(mode: DiskViewMode) -> Self {
        let mut views = Self::list();
        match mode {
            DiskViewMode::List => (),
            DiskViewMode::Treemap => views.toggle(View::Treemap),
            DiskViewMode::Sunburst => views.toggle(View::Sunburst),
        }
        views
    }

    fn choices(resource: Resource) -> &'static [View] {
        use View::*;
        if resource == Resource::Disk {
            &[List, Treemap, Sunburst, Tree]
        } else {
            &[List, Treemap, Sunburst, Tree, Apps]
        }
    }

    pub fn valid(&self, resource: Resource) -> bool {
        !self.order.is_empty()
            && self.weights.len() == self.order.len()
            && self
                .weights
                .iter()
                .all(|w| w.is_finite() && *w > 0. && *w <= 10.)
            && self
                .order
                .iter()
                .enumerate()
                .all(|(i, v)| Self::choices(resource).contains(v) && !self.order[..i].contains(v))
    }

    pub fn has_chart(&self) -> bool {
        self.order.iter().any(|v| v.chart())
    }

    pub fn contains(&self, v: View) -> bool {
        self.order.contains(&v)
    }

    pub fn multiple(&self) -> bool {
        self.order.len() > 1
    }

    pub fn toggle(&mut self, v: View) {
        if let Some(i) = self.order.iter().position(|x| *x == v) {
            if self.multiple() {
                self.order.remove(i);
                self.weights.remove(i);
            }
        } else {
            let index = if v == View::Tree { 0 } else { self.order.len() };
            self.order.insert(index, v);
            self.weights
                .insert(index, if v == View::Tree { 0.72 } else { 1. });
        }
    }

    pub fn toggle_list(&mut self) {
        if self.order == [View::List] {
            self.toggle(View::Treemap)
        } else {
            self.toggle(View::List)
        }
    }

    pub fn cycle_disk(&mut self) {
        let mode = if self.contains(View::Treemap) {
            DiskViewMode::Treemap
        } else if self.contains(View::Sunburst) {
            DiskViewMode::Sunburst
        } else {
            DiskViewMode::List
        };
        let mut next = Self::disk(mode.next());
        if self.contains(View::Tree) {
            next.toggle(View::Tree)
        }
        *self = next;
    }

    pub fn controls(&mut self, ui: &mut Ui, resource: Resource, theme: &Theme) {
        ui.separator();
        let mut items = self.order.clone();
        items.extend(
            Self::choices(resource)
                .iter()
                .filter(|v| !self.contains(**v)),
        );
        let mut target = None;
        let mut dragged = None;
        for v in items {
            let on = self.contains(v);
            let label = if on {
                format!(tr!(active_view_fmt), v.label())
            } else {
                format!(tr!(add_view_fmt), v.label())
            };
            let button = egui::Button::new(RichText::new(label).size(13.).color(if on {
                theme.text
            } else {
                theme.text_dim
            }))
            .min_size(Vec2::new(0., 27.))
            .fill(with_alpha(theme.accent, if on { 0.19 } else { 0.02 }))
            .stroke(egui::Stroke::new(
                1.,
                if on { theme.accent } else { theme.stroke },
            ))
            .corner_radius(6.)
            .sense(if on {
                Sense::click_and_drag()
            } else {
                Sense::click()
            });
            let r = ui.push_id(v, |ui| ui.add(button)).inner;
            if r.clicked() {
                self.toggle(v);
            }
            if on && r.contains_pointer() {
                target = Some((v, r.rect));
            }
            if on && (r.dragged() || r.drag_stopped()) {
                dragged = Some((v, r.drag_stopped()));
            }
            if on && self.multiple() {
                r.on_hover_text(tr!(move_view));
            }
        }
        if let Some((v, drop)) = dragged
            && let Some((dest, rect)) = target
            && dest != v
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            if let Some(i) = self.order.iter().position(|x| *x == v)
                && let Some(j) = self.order.iter().position(|x| *x == dest)
            {
                let x = if i < j {
                    rect.right() + 3.
                } else {
                    rect.left() - 3.
                };
                ui.painter()
                    .vline(x, rect.y_range(), egui::Stroke::new(2., theme.accent));
                if !drop {
                    return;
                }
                self.order.remove(i);
                self.order.insert(j, v);
                let w = self.weights.remove(i);
                self.weights.insert(j, w);
            }
        }
    }

    pub fn panels(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        mut show: impl FnMut(&mut Ui, View, bool),
    ) {
        let n = self.order.len();
        if n == 0 {
            return;
        }
        let width = ui.available_width();
        let stacked = width < 260. * n as f32;
        let gap = 10.;
        let height = ui
            .available_height()
            .max(if stacked { 210. * n as f32 } else { 210. });
        let length = (if stacked { height } else { width }) - gap * (n - 1) as f32;
        let total = self.weights.iter().sum::<f32>();
        let min = if stacked { 145. } else { 170. };
        let mut sizes: Vec<_> = self.weights.iter().map(|w| length * w / total).collect();
        if n > 1 && sizes.iter().any(|s| *s < min) {
            for (size, w) in sizes.iter_mut().zip(&self.weights) {
                *size = min + (length - min * n as f32) * w / total;
            }
        }
        let (area, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
        let mut pos = area.min;
        let size = |s| {
            if stacked {
                Vec2::new(width, s)
            } else {
                Vec2::new(s, height)
            }
        };
        let step = |s| {
            if stacked {
                Vec2::new(0., s)
            } else {
                Vec2::new(s, 0.)
            }
        };
        for (i, &v) in self.order.iter().enumerate() {
            let rect = egui::Rect::from_min_size(pos, size(sizes[i]));
            let builder = egui::UiBuilder::new()
                .id_salt(v)
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min));
            ui.scope_builder(builder, |ui| {
                ui.shrink_clip_rect(rect);
                show(ui, v, i == 0);
            });
            pos += step(sizes[i]);
            if i + 1 == n {
                break;
            }
            let grip = egui::Rect::from_min_size(pos, size(gap));
            let r = ui
                .interact(grip, ui.scope_id().with(("divider", i)), Sense::drag())
                .on_hover_cursor(if stacked {
                    egui::CursorIcon::ResizeVertical
                } else {
                    egui::CursorIcon::ResizeHorizontal
                });
            let handle = if stacked {
                Vec2::new(32., 3.)
            } else {
                Vec2::new(3., 32.)
            };
            ui.painter().rect_filled(
                egui::Rect::from_center_size(grip.center(), handle),
                2.,
                if r.dragged() || r.hovered() {
                    theme.accent
                } else {
                    theme.stroke
                },
            );
            if r.dragged() {
                let delta = if stacked {
                    r.drag_delta().y
                } else {
                    r.drag_delta().x
                };
                let delta = delta.clamp(min - sizes[i], sizes[i + 1] - min);
                self.weights = sizes.iter().map(|s| s * n as f32 / length).collect();
                self.weights[i] += delta * n as f32 / length;
                self.weights[i + 1] -= delta * n as f32 / length;
            }
            pos += step(gap);
        }
    }
}

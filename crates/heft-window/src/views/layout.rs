use crate::state::{PaneState, ViewPanel, Views};
use ViewPanel::*;
use egui::{
    Align, CursorIcon, Key, Layout, Modifiers, Rect, Response, Sense, TextEdit, Ui, UiBuilder, Vec2,
};
use heft_core::Resource;
use heft_ui::{PILL_HEIGHT, PillStyle, Theme, pill_button, tr};

const ONE_ROW_TOOLBAR: f32 = 680.0;
const SEARCH_WIDTH: f32 = 180.0;

pub(super) fn toolbar<Context, Action>(
    ui: &mut Ui,
    context: &mut Context,
    place: Option<impl FnOnce(&mut Ui, &mut Context) -> Option<Action>>,
    tools: impl FnOnce(&mut Ui, &mut Context) -> Option<Action>,
) -> Option<Action> {
    let is_one_row = ui.available_width() >= ONE_ROW_TOOLBAR;
    let (above, beside) = if is_one_row {
        (None, place)
    } else {
        (place, None)
    };
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = PILL_HEIGHT;
        let opened = above.and_then(|place| ui.horizontal(|ui| place(ui, context)).inner);
        let row = Vec2::new(ui.available_width(), PILL_HEIGHT);
        let layout = Layout::right_to_left(Align::Center).with_main_wrap(!is_one_row);
        let chosen = ui.allocate_ui_with_layout(row, layout, |ui| {
            let chosen = tools(ui, context);
            let left = Layout::left_to_right(Align::Center);
            let beside = beside.map(|place| ui.with_layout(left, |ui| place(ui, context)).inner);
            beside.flatten().or(chosen)
        });
        opened.or(chosen.inner)
    })
    .inner
}

pub(super) fn search_field(
    ui: &mut Ui,
    query: &mut String,
    hint: &str,
    wants_focus: &mut bool,
) -> Response {
    let field = TextEdit::singleline(query)
        .id(egui::Id::unique(("page_search", hint)))
        .hint_text(hint)
        .desired_width(SEARCH_WIDTH);
    let field = ui.add(field);
    if std::mem::take(wants_focus) {
        field.request_focus();
    }
    field
}

impl PaneState {
    pub fn view_bar<R>(
        &mut self,
        ui: &mut Ui,
        resource: Resource,
        theme: &Theme,
        left: impl FnOnce(&mut Ui, &mut Self) -> R,
    ) -> R {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().interact_size.y = PILL_HEIGHT;
            ui.set_row_height(PILL_HEIGHT);
            let result = left(ui, self);
            if let Some(views) = self.layouts.get_mut(&resource) {
                views.controls(ui, resource, theme);
            } else {
                let mut views = self.views(resource);
                if views.controls(ui, resource, theme) {
                    self.layouts.insert(resource, views);
                }
            }
            result
        })
        .inner
    }

    pub fn show_views(
        &mut self,
        ui: &mut Ui,
        resource: Resource,
        theme: &Theme,
        mut show: impl FnMut(&mut Ui, &mut Self, ViewPanel, bool),
    ) {
        let mut views = self.views(resource);
        let before = (!self.layouts.contains_key(&resource)).then(|| views.clone());
        if self.takes_keys && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Backslash)) {
            views.toggle_split(resource);
        }
        let cycle = self.takes_keys && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::V));
        if cycle && resource == Resource::Disk {
            views.cycle_disk();
        }
        let visible: Vec<_> = views.visible().collect();
        self.focus_visible(&visible, cycle);
        views.panels(ui, &visible, theme, |ui, panel| {
            let listens = self.panel_takes_keys(ui, panel);
            let rect = ui.available_rect_before_wrap();
            show(ui, self, panel, listens);
            if visible.len() > 1 && self.focused(panel) {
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
    fn controls(&mut self, ui: &mut Ui, resource: Resource, theme: &Theme) -> bool {
        let text = egui::WidgetText::from(tr!(views)).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        let width = text.size().x
            + Self::choices(resource)
                .iter()
                .map(|panel| heft_ui::pill_width(ui, panel.label()) + ui.spacing().item_spacing.x)
                .sum::<f32>();
        if ui.available_rect_before_wrap().width() < width {
            ui.end_row();
            ui.set_row_height(PILL_HEIGHT);
        }
        ui.add_space((ui.available_rect_before_wrap().width() - width).max(0.));
        ui.label(text);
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
            return true;
        }
        if let Some((from, drop)) = source
            && let Some((to, rect)) = target
            && from != to
        {
            let x = if self.visible().take_while(|p| *p != to).any(|p| p == from) {
                rect.right() + 3.
            } else {
                rect.left() - 3.
            };
            ui.painter()
                .vline(x, rect.y_range(), egui::Stroke::new(2., theme.accent));
            if drop {
                self.move_to(from, to);
                return true;
            }
        }
        false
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
        let total: f32 = visible.iter().map(|&panel| self.weight(panel)).sum();
        let space = length - n * minimum;
        let (area, _) = ui.allocate_exact_size(size, Sense::hover());
        let mut rect = area;
        let mut resize = None;
        for (i, &panel) in visible.iter().enumerate() {
            rect.max[axis] = rect.min[axis] + minimum + space * self.weight(panel) / total;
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
                let movement = pointer[axis] - rect.center()[axis];
                resize = Some((panel, visible[i + 1], movement * total / space));
            }
            rect.min[axis] = rect.max[axis];
        }
        if let Some((left, right, delta)) = resize {
            self.resize(left, right, delta);
        }
    }
}

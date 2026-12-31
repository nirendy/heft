mod draw;
mod flows;
mod layout;

use super::{TreeInteraction, TreeView, Unused, show_tooltip};
use crate::theme::{Theme, ThemeKind, with_alpha};
use crate::tr;
use crate::widgets::{cr, text_center};
use draw::Label;
use egui::{CursorIcon, FontId, Pos2, Sense, Stroke, StrokeKind, Ui, Vec2, vec2};
use flows::FlowKind;
use heft_core::tree::VirtualNodeId;
use layout::{Stage, layout};
use std::collections::HashMap;

const PADDING: f32 = 12.0;

#[derive(Clone, PartialEq, Eq, Debug)]
struct SankeySig {
    tree_version: u64,
    focus_vid: VirtualNodeId,
    selected_vid: Option<VirtualNodeId>,
    size: [i32; 2],
    theme: ThemeKind,
    unused: Unused,
}

#[derive(Clone, Debug, Default)]
pub struct SankeyAnimator {
    stages: Vec<Stage>,
    emphasis: Vec<f32>,
    sig: Option<SankeySig>,
}

pub(super) fn paint(
    ui: &mut Ui,
    input: TreeView<'_>,
    animator: &mut SankeyAnimator,
    list_hover: Option<u64>,
    theme: &Theme,
    mut out: TreeInteraction,
) -> TreeInteraction {
    if input.can_go_up && ui.small_button(tr!(up_2)).clicked() {
        out.go_up = true;
    }
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click());
    let area = rect.shrink(PADDING);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, cr(8.0), theme.bg_bottom);

    let sig = SankeySig {
        tree_version: input.tree_version,
        focus_vid: input.focus_vid,
        selected_vid: input.selected_vid,
        size: [area.width().round() as i32, area.height().round() as i32],
        theme: theme.kind,
        unused: input.unused,
    };
    if animator.sig.as_ref() != Some(&sig) {
        animator.arrange(&input, area.size(), theme);
        animator.sig = Some(sig);
    }

    let origin = area.min.to_vec2();
    let labels = draw::labels(&animator.stages, &painter, &input, area.height());
    let hovered = response
        .hover_pos()
        .and_then(|pointer| animator.stage_at(pointer - origin, &labels));
    let from_list = || {
        let mut stages = animator.stages.iter();
        list_hover.and_then(|key| stages.position(|stage| stage.flow.key == key))
    };
    let lit = hovered.or_else(from_list);
    let dt = ui.input(|i| i.stable_dt.clamp(0.001, 0.05));
    if animator.fade(dt, lit) {
        ui.ctx().request_repaint();
    }

    draw::ribbons(&animator.stages, &animator.emphasis, &painter, origin);
    for (index, stage) in animator.stages.iter().enumerate() {
        let bar = stage.bar.translate(origin);
        let strength = draw::bar_strength(animator.emphasis[index]);
        painter.rect_filled(bar, cr(2.0), with_alpha(stage.flow.color, strength));
        let outline = if hovered == Some(index) {
            theme.text
        } else if input.selected_vid.map(FlowKind::Node) == Some(stage.flow.kind) {
            theme.accent
        } else {
            continue;
        };
        let stroke = Stroke::new(1.8_f32, outline);
        painter.rect_stroke(bar.expand(1.5), cr(3.0), stroke, StrokeKind::Outside);
    }
    for label in &labels {
        let strength = 0.45 + 0.55 * animator.emphasis[label.stage];
        label.paint(&painter, origin, with_alpha(theme.text, strength));
    }

    if animator.stages.is_empty() {
        let message = if input.is_scanning {
            tr!(scanning)
        } else {
            tr!(no_items_in_this_view)
        };
        let font = FontId::proportional(12.5);
        text_center(&painter, rect.center(), message, font, theme.text_dim);
    }

    let Some(stage) = hovered.map(|index| &animator.stages[index]) else {
        return out;
    };
    let is_root = stage.parent.is_none();
    if let FlowKind::Node(id) = stage.flow.kind {
        out.hovered_vid = Some(id);
        if !is_root || input.can_go_up {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if response.clicked() {
            if !is_root {
                out.clicked_vid = Some(id);
            } else if input.can_go_up {
                out.go_up = true;
            }
        }
        if response.secondary_clicked() {
            out.menu_vid = Some(id);
        }
    }
    if !is_root || input.unused.busy().is_none() {
        let flow = &stage.flow;
        let value = input.tooltip_value(flow.size, flow.kind == FlowKind::Unused);
        let detail = flow.detail(input.unused);
        show_tooltip(response, &flow.label, &value, detail.as_deref(), theme);
    }
    out
}

impl SankeyAnimator {
    fn arrange(&mut self, input: &TreeView<'_>, size: Vec2, theme: &Theme) {
        let previous: Vec<u64> = self.stages.iter().map(|stage| stage.flow.key).collect();
        self.stages = layout(input, size, &previous, theme);
        let before: HashMap<u64, f32> = previous.into_iter().zip(self.emphasis.drain(..)).collect();
        let keys = self.stages.iter().map(|stage| stage.flow.key);
        self.emphasis = keys
            .map(|key| before.get(&key).copied().unwrap_or(1.0))
            .collect();
    }

    fn fade(&mut self, dt: f32, lit: Option<usize>) -> bool {
        let connected = lit.map(|index| self.connected_to(index));
        let k = 1.0 - (-dt * 12.0).exp();
        let mut fading = false;
        for (index, emphasis) in self.emphasis.iter_mut().enumerate() {
            let is_lit = connected.as_ref().is_none_or(|connected| connected[index]);
            let target = if is_lit { 1.0 } else { 0.0 };
            if (target - *emphasis).abs() < 0.01 {
                *emphasis = target;
            } else {
                *emphasis += (target - *emphasis) * k;
                fading = true;
            }
        }
        fading
    }

    fn connected_to(&self, index: usize) -> Vec<bool> {
        let mut connected = vec![false; self.stages.len()];
        connected[index] = true;
        for (at, stage) in self.stages.iter().enumerate().skip(index + 1) {
            connected[at] = stage.parent.is_some_and(|parent| connected[parent]);
        }
        let mut above = self.stages[index].parent;
        while let Some(parent) = above {
            connected[parent] = true;
            above = self.stages[parent].parent;
        }
        connected
    }

    fn stage_at(&self, point: Pos2, labels: &[Label]) -> Option<usize> {
        let mut stages = self.stages.iter();
        let bar = stages.position(|stage| stage.bar.expand2(vec2(3.0, 1.0)).contains(point));
        let on_label = || {
            let label = labels.iter().find(|label| label.rect.contains(point));
            label.map(|label| label.stage)
        };
        let on_ribbon = |stage: &Stage| {
            let ribbon = stage.ribbon.as_ref();
            ribbon.is_some_and(|ribbon| ribbon.contains(point))
        };
        bar.or_else(on_label)
            .or_else(|| self.stages.iter().position(on_ribbon))
    }
}

use super::{FREE_KEY, TreeInteraction, TreeView, Unused, address_key, group_key, show_tooltip};
use crate::theme::{Theme, ThemeKind, lerp_color, lighten_capped, with_alpha};
use crate::tr;
use crate::widgets::{cr, glow, text_center, truncate_text};
use egui::epaint::TextShape;
use egui::{
    self, Align2, Color32, CursorIcon, FontId, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui,
    Vec2,
};
use heft_core::tree::{VirtualNodeId, VirtualNodeKind, VirtualTree};
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

const MIN_PX: f32 = 4.0;
const MIN_LABEL_PX: f32 = 24.0;
const MAX_SEGMENTS: usize = 8_000;
const MAX_RINGS: usize = 5;
const ROOMY_CENTER: f32 = 36.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SunburstSegKind {
    Node(VirtualNodeId),
    Aggregate {
        parent: VirtualNodeId,
        skip: usize,
        count: usize,
    },
    Free,
}

#[derive(Clone, Debug)]
pub struct SunburstSeg {
    pub key: u64,
    pub node: VirtualNodeId,
    pub kind: SunburstSegKind,
    pub a0: f32,
    pub a1: f32,
    pub depth: u8,
    pub color: Color32,
    pub size: u64,
    pub label: String,
    pub path_hint: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub center: Pos2,
    pub r0: f32,
    pub ring: f32,
}

impl Geometry {
    pub fn new(center: Pos2, radius: f32, rings: f32) -> Self {
        let r0 = radius * 0.21;
        let ring = (radius - r0) / rings.max(1.0);
        Self { center, r0, ring }
    }

    pub fn radii(&self, d: f32) -> (f32, f32) {
        let d = d.max(0.0);
        let inner = self.r0 * d.min(1.0) + (d - 1.0).max(0.0) * self.ring;
        let thick = self.r0 + (self.ring - self.r0) * d.min(1.0);
        (inner, inner + thick)
    }

    pub fn polar(&self, p: Pos2) -> (f32, f32) {
        let v = p - self.center;
        let r = v.length();
        let a = v.x.atan2(-v.y).rem_euclid(TAU);
        (r, a)
    }

    pub fn point(&self, r: f32, a: f32) -> Pos2 {
        self.center + Vec2::new(a.sin(), -a.cos()) * r
    }
}

#[derive(Clone, Debug)]
pub struct AnimSlice {
    pub key: u64,
    pub node: VirtualNodeId,
    pub kind: SunburstSegKind,
    pub a0: f32,
    pub a1: f32,
    pub d: f32,
    pub color: Color32,
    pub alpha: f32,
    pub grow: f32,
    pub hover: f32,
    pub alive: bool,
    pub size: u64,
    pub label: String,
    pub path_hint: Option<String>,
    t_a0: f32,
    t_a1: f32,
    t_d: f32,
    t_color: Color32,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct LayoutSig {
    tree_version: u64,
    focus_vid: VirtualNodeId,
    radius_px: i32,
    theme: ThemeKind,
    unused: Unused,
}

#[derive(Clone, Debug, Default)]
pub struct SunburstAnimator {
    anims: HashMap<u64, AnimSlice>,
    pub order: Vec<u64>,
    pub settled: bool,
    sig: Option<LayoutSig>,
    has_had_slices: bool,
    rings: f32,
    t_rings: f32,
}

impl SunburstAnimator {
    pub fn color(&self, key: u64) -> Option<Color32> {
        self.anims.get(&key).map(|slice| slice.color)
    }

    pub fn reset(&mut self) {
        self.anims.clear();
        self.order.clear();
        self.settled = false;
        self.sig = None;
        self.has_had_slices = false;
        self.rings = 0.0;
    }

    fn set_target(&mut self, segs: &[SunburstSeg], intro: bool) {
        self.t_rings = f32::from(segs.iter().map(|s| s.depth).max().unwrap_or(0));
        if self.rings == 0.0 {
            self.rings = self.t_rings;
        }
        for a in self.anims.values_mut() {
            a.alive = false;
        }
        self.order.clear();
        for s in segs {
            self.order.push(s.key);
            match self.anims.get_mut(&s.key) {
                Some(a) => {
                    a.alive = true;
                    a.kind = s.kind;
                    a.node = s.node;
                    a.size = s.size;
                    a.label.clone_from(&s.label);
                    a.path_hint.clone_from(&s.path_hint);
                    a.t_a0 = s.a0;
                    a.t_a1 = s.a1;
                    a.t_d = s.depth as f32;
                    a.t_color = s.color;
                }
                None => {
                    let delay = if intro {
                        -0.10 * s.depth as f32 - 0.22 * (s.a0 / TAU)
                    } else {
                        0.0
                    };
                    self.anims.insert(
                        s.key,
                        AnimSlice {
                            key: s.key,
                            node: s.node,
                            kind: s.kind,
                            a0: s.a0,
                            a1: s.a1,
                            d: s.depth as f32,
                            color: s.color,
                            alpha: 0.0,
                            grow: delay,
                            hover: 0.0,
                            alive: true,
                            size: s.size,
                            label: s.label.clone(),
                            path_hint: s.path_hint.clone(),
                            t_a0: s.a0,
                            t_a1: s.a1,
                            t_d: s.depth as f32,
                            t_color: s.color,
                        },
                    );
                }
            }
        }
        self.settled = false;
    }

    fn step(&mut self, dt: f32, hovered: Option<u64>) -> bool {
        let k = 1.0 - (-dt * 11.0).exp();
        let kh = 1.0 - (-dt * 18.0).exp();
        self.rings += (self.t_rings - self.rings) * k;
        let mut moving = (self.t_rings - self.rings).abs() > 1e-3;
        self.anims.retain(|_, a| a.alive || a.alpha > 0.01);
        for a in self.anims.values_mut() {
            let h_target = if Some(a.key) == hovered { 1.0 } else { 0.0 };
            a.hover += (h_target - a.hover) * kh;
            if a.alive {
                a.a0 += (a.t_a0 - a.a0) * k;
                a.a1 += (a.t_a1 - a.a1) * k;
                a.d += (a.t_d - a.d) * k;
                a.color = lerp_color(a.color, a.t_color, (k * 1.25).min(1.0));
                a.alpha += (1.0 - a.alpha) * k;
                a.grow = (a.grow + dt * 3.0).min(1.0);
                if (a.t_a0 - a.a0).abs() > 1e-4
                    || (a.t_a1 - a.a1).abs() > 1e-4
                    || (a.t_d - a.d).abs() > 1e-3
                    || a.alpha < 0.995
                    || a.grow < 1.0
                {
                    moving = true;
                }
            } else {
                a.alpha = (a.alpha - a.alpha * k * 1.4 - dt * 0.6).max(0.0);
                moving = true;
            }
            if (a.hover - h_target).abs() > 0.01 {
                moving = true;
            }
        }
        self.settled = !moving;
        moving
    }

    fn draw_order(&self) -> Vec<&AnimSlice> {
        let mut out: Vec<&AnimSlice> = self
            .order
            .iter()
            .filter_map(|k| self.anims.get(k))
            .collect();
        for a in self.anims.values() {
            if !a.alive {
                out.push(a);
            }
        }
        out
    }
}

type LayoutTask<'a> = (&'a [VirtualNodeId], VirtualNodeId, u64, f32, f32, u8);

fn layout_sunburst(
    vtree: &VirtualTree,
    focus_vid: VirtualNodeId,
    geo: &Geometry,
    rings: usize,
    theme: &Theme,
    unused: Unused,
    change_shares: Option<&[f32]>,
) -> Vec<SunburstSeg> {
    let mut out = Vec::with_capacity(512);
    let Some(focus) = vtree.get(focus_vid) else {
        return out;
    };
    let total = focus.size;
    out.push(SunburstSeg {
        key: address_key(&focus.address),
        node: focus_vid,
        kind: SunburstSegKind::Node(focus_vid),
        a0: 0.0,
        a1: TAU,
        depth: 0,
        color: theme.surface,
        size: total,
        label: focus.label.clone(),
        path_hint: focus.path_hint.clone(),
    });
    let unused_amount = unused.amount();
    if total == 0 && unused_amount == 0 {
        return out;
    }

    let whole = total.saturating_add(unused_amount);
    let used_angle = TAU * (total as f64 / whole as f64) as f32;
    if unused_amount > 0 {
        out.push(SunburstSeg {
            key: FREE_KEY,
            node: focus_vid,
            kind: SunburstSegKind::Free,
            a0: used_angle,
            a1: TAU,
            depth: 1,
            color: lerp_color(theme.bg_top, theme.text_faint, 0.30),
            size: unused_amount,
            label: unused.label().to_string(),
            path_hint: None,
        });
    }

    let kids = vtree.children_of(focus_vid);
    let mut stack: Vec<LayoutTask<'_>> = vec![(kids, focus_vid, whole, 0.0, TAU, 1)];

    while let Some((items, parent_vid, parent_size, a0, span, depth)) = stack.pop() {
        if out.len() >= MAX_SEGMENTS || depth as usize > rings || parent_size == 0 {
            continue;
        }
        let (r_in, r_out) = geo.radii(depth as f32);
        let min_angle = MIN_PX / ((r_in + r_out) * 0.5).max(1.0);
        let mut a = a0;
        let parent_addr = vtree.get(parent_vid).map_or("", |n| n.address.as_str());

        for (i, &cid) in items.iter().enumerate() {
            let Some(node) = vtree.get(cid) else { continue };
            let ang = span * (node.size as f64 / parent_size as f64) as f32;
            if ang < min_angle && i + 1 < items.len() {
                let rest: u64 = items[i..]
                    .iter()
                    .filter_map(|id| vtree.get(*id))
                    .map(|n| n.size)
                    .sum();
                let ang_rest = span * (rest as f64 / parent_size as f64) as f32;
                if ang_rest >= min_angle * 0.6 {
                    out.push(SunburstSeg {
                        key: group_key(parent_addr, i),
                        node: parent_vid,
                        kind: SunburstSegKind::Aggregate {
                            parent: parent_vid,
                            skip: i,
                            count: items.len() - i,
                        },
                        a0: a,
                        a1: a + ang_rest,
                        depth,
                        color: theme.aggregate_color(),
                        size: rest,
                        label: format!(tr!(smaller_items_fmt), items.len() - i),
                        path_hint: None,
                    });
                }
                break;
            }
            if ang < min_angle * 0.25 {
                break;
            }

            let mid = (a + ang * 0.5) / used_angle;
            let is_leaf = matches!(
                node.kind,
                VirtualNodeKind::File { .. } | VirtualNodeKind::Process { .. }
            );
            let changed = change_shares.and_then(|shares| shares.get(cid));
            let color = if let Some(&share) = changed {
                theme.change_color(share)
            } else if node.label.starts_with("Unmarked")
                || matches!(node.kind, VirtualNodeKind::OtherFiles)
            {
                theme.aggregate_color()
            } else {
                theme.segment_color(mid, depth as usize, is_leaf)
            };

            out.push(SunburstSeg {
                key: address_key(&node.address),
                node: cid,
                kind: SunburstSegKind::Node(cid),
                a0: a,
                a1: a + ang,
                depth,
                color,
                size: node.size,
                label: node.label.clone(),
                path_hint: node.path_hint.clone(),
            });

            if !node.children.is_empty()
                && (depth as usize) < rings
                && ang > min_angle * 0.9
                && node.size > 0
            {
                stack.push((&node.children, cid, node.size, a, ang, depth + 1));
            }
            a += ang;
        }
    }

    out
}

pub(super) fn paint(
    ui: &mut Ui,
    input: TreeView<'_>,
    animator: &mut SunburstAnimator,
    hover: &mut Option<u64>,
    theme: &Theme,
) -> TreeInteraction {
    let prev_hovered_key = *hover;
    let TreeView {
        vtree,
        tree_version,
        focus_vid,
        selected_vid,
        unused,
        change_shares,
        is_scanning,
        can_go_up,
        ..
    } = input;
    let mut out = TreeInteraction::default();
    let avail = ui.available_size();
    let (rect, resp) = ui.allocate_exact_size(avail, Sense::click());
    let radius = (rect.width().min(rect.height()) * 0.5 - 14.0).max(40.0);
    let sig = LayoutSig {
        tree_version,
        focus_vid,
        radius_px: radius.round() as i32,
        theme: theme.kind,
        unused,
    };
    if animator.sig.as_ref() != Some(&sig) {
        let segs = layout_sunburst(
            vtree,
            focus_vid,
            &Geometry::new(rect.center(), radius, MAX_RINGS as f32),
            MAX_RINGS,
            theme,
            unused,
            change_shares,
        );
        let intro = !animator.has_had_slices && segs.len() > 1;
        if segs.len() > 1 {
            animator.has_had_slices = true;
        }
        animator.set_target(&segs, intro);
        animator.sig = Some(sig);
    }
    let geo = Geometry::new(rect.center(), radius, animator.rings);

    let slice_radii = |slice: &AnimSlice| {
        if matches!(slice.kind, SunburstSegKind::Free) {
            (geo.r0, radius)
        } else {
            geo.radii(slice.d)
        }
    };
    let pointer = resp.hover_pos();
    let mut hovered_key_now: Option<u64> = None;
    if let Some(pos) = pointer {
        let (r, a) = geo.polar(pos);
        if r <= geo.r0 {
            hovered_key_now = animator.order.first().copied();
        } else {
            for &key in animator.order.iter().skip(1) {
                if let Some(s) = animator.anims.get(&key)
                    && s.alive
                    && s.grow > 0.05
                {
                    let (r_in, r_out) = slice_radii(s);
                    if r >= r_in && r <= r_out && a >= s.a0 && a <= s.a1 {
                        hovered_key_now = Some(key);
                        break;
                    }
                }
            }
        }
    }

    let dt = ui.input(|i| i.stable_dt.clamp(0.001, 0.05));
    let moving = animator.step(dt, hovered_key_now.or(prev_hovered_key));
    if moving || is_scanning {
        ui.ctx().request_repaint();
    }

    let hovered_slice = hovered_key_now
        .and_then(|k| animator.anims.get(&k))
        .cloned();
    if let Some(ref h) = hovered_slice {
        *hover = Some(h.key);
        if let SunburstSegKind::Node(vid) = h.kind {
            out.hovered_vid = Some(vid);
        }
        if h.d >= 0.5 || can_go_up {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
    } else if let Some(pk) = prev_hovered_key {
        *hover = Some(pk);
    }

    let p = ui.painter_at(rect);
    glow(
        &p,
        geo.center,
        radius * 1.15,
        with_alpha(theme.accent, 0.08),
    );

    let mut batch_mesh = Mesh::default();
    let mut seam_lines: Vec<Shape> = Vec::new();
    let ordered = animator.draw_order();
    let mut hovered_outline: Option<(f32, f32, f32, f32, Color32)> = None;
    let seam_stroke = Stroke::new(1.0_f32, with_alpha(theme.bg_bottom, 0.55));

    for s in &ordered {
        if s.d < 0.5 || s.alpha <= 0.01 || s.grow <= 0.0 {
            continue;
        }
        let span = s.a1 - s.a0;
        if span < 0.002 {
            continue;
        }
        let grow_eased = 1.0 - (1.0 - s.grow.clamp(0.0, 1.0)).powi(3);
        let (r_in_base, r_out_base) = slice_radii(s);
        let r_in = r_in_base + 0.75;
        let r_out = r_in + ((r_out_base - 0.75 - r_in_base) * grow_eased).max(0.0) + s.hover * 4.5;
        if r_out <= r_in {
            continue;
        }

        let is_selected = selected_vid
            .is_some_and(|sid| matches!(s.kind, SunburstSegKind::Node(nid) if nid == sid));
        let mut fill = s.color;
        if s.hover > 0.01 {
            let target_hover = if theme.dark {
                lighten_capped(fill, 0.08, 0.68)
            } else {
                lighten_capped(fill, -0.07, 0.66)
            };
            fill = lerp_color(fill, target_hover, s.hover);
        }
        fill = with_alpha(fill, s.alpha);
        append_annular_sector(&mut batch_mesh, &geo, r_in, r_out, s.a0, s.a1, fill);
        if span > 0.012 {
            append_sector_seams(&mut seam_lines, &geo, r_in, r_out, s.a0, s.a1, seam_stroke);
        }

        if hovered_key_now == Some(s.key) || is_selected {
            let stroke_col = if hovered_key_now == Some(s.key) {
                with_alpha(theme.text, 0.92)
            } else {
                theme.accent
            };
            hovered_outline = Some((r_in, r_out, s.a0, s.a1, stroke_col));
        }
    }

    if !batch_mesh.indices.is_empty() {
        p.add(Shape::mesh(batch_mesh));
    }
    for sh in seam_lines {
        p.add(sh);
    }

    for s in &ordered {
        if s.d >= 0.5 && s.d <= 2.2 && s.alpha > 0.45 && s.grow > 0.65 && (s.a1 - s.a0) > 0.34 {
            let (r_in, r_out) = slice_radii(s);
            let mid_r = (r_in + r_out) * 0.5 + s.hover * 3.0;
            let mid_a = (s.a0 + s.a1) * 0.5;
            let font = FontId::proportional(11.0);
            let room = label_room(mid_r, r_out, s.a1 - s.a0, font.size);
            let txt = truncate_text(&p, &s.label, &font, room.min(110.0));
            if room >= MIN_LABEL_PX && !txt.is_empty() {
                let fg = if theme.dark {
                    Color32::from_rgba_unmultiplied(255, 255, 255, (235.0 * s.alpha) as u8)
                } else {
                    Color32::from_rgba_unmultiplied(20, 24, 34, (240.0 * s.alpha) as u8)
                };
                let galley = p.layout_no_wrap(txt, font, fg);
                let corner = geo.point(mid_r, mid_a) - galley.size() * 0.5;
                let turned = TextShape::new(corner, galley, fg)
                    .with_angle_and_anchor(label_angle(mid_a), Align2::CENTER_CENTER);
                p.add(turned);
            }
        }
    }

    if let Some((r_in, r_out, a0, a1, col)) = hovered_outline {
        paint_annular_outline(&p, &geo, r_in, r_out, a0, a1, Stroke::new(1.8_f32, col));
    }

    let focus_node = vtree.get(focus_vid);
    let center_hovered = hovered_slice.as_ref().is_some_and(|h| h.d < 0.5);
    let center_fill = if center_hovered && can_go_up {
        theme.surface_hi
    } else {
        theme.surface
    };
    p.circle_filled(geo.center, geo.r0 - 2.0, center_fill);
    p.circle_stroke(
        geo.center,
        geo.r0 - 2.0,
        Stroke::new(
            1.5_f32,
            if center_hovered && can_go_up {
                theme.accent
            } else {
                theme.stroke
            },
        ),
    );

    if is_scanning {
        let t = ui.input(|i| i.time) as f32;
        let a0 = (t * 2.8) % TAU;
        let mut pts = Vec::with_capacity(20);
        for i in 0..=18 {
            let a = a0 + 1.4 * (i as f32 / 18.0);
            pts.push(geo.point(geo.r0 - 2.0, a));
        }
        p.add(Shape::line(pts, Stroke::new(2.5_f32, theme.accent)));
    }

    if let Some(fn_node) = focus_node {
        let is_roomy = geo.r0 >= ROOMY_CENTER;
        let title_font = FontId::proportional(12.5);
        let busy = match unused {
            Unused::Cpu {
                idle_pct_hundredths,
                ..
            } => Some(10_000u64.saturating_sub(idle_pct_hundredths)),
            _ => None,
        };
        let title = if busy.is_some() {
            tr!(cpu_busy).to_owned()
        } else if can_go_up && center_hovered && !is_roomy {
            tr!(up_2).to_owned()
        } else {
            truncate_text(&p, &fn_node.label, &title_font, geo.r0 * 1.55)
        };
        text_center(
            &p,
            geo.center - Vec2::new(0.0, 10.0),
            &title,
            title_font,
            theme.text,
        );
        let size = |font: f32| {
            let text = vtree.unit.format(busy.unwrap_or(fn_node.size));
            p.layout_no_wrap(text, FontId::proportional(font), theme.accent)
        };
        let full = size(13.5);
        let fit = (geo.r0 * 1.7 / full.size().x).min(1.0);
        let galley = if fit < 1.0 { size(13.5 * fit) } else { full };
        let corner = geo.center + Vec2::new(0.0, 8.0) - galley.size() * 0.5;
        p.galley(corner, galley, theme.accent);
        if can_go_up && is_roomy {
            text_center(
                &p,
                geo.center + Vec2::new(0.0, 25.0),
                tr!(up_2),
                FontId::proportional(10.5),
                theme.text_dim,
            );
        }
    }

    if resp.clicked()
        && let Some(ref h) = hovered_slice
    {
        if h.d < 0.5 {
            if can_go_up {
                out.go_up = true;
            }
        } else if let SunburstSegKind::Node(vid) = h.kind {
            out.clicked_vid = Some(vid);
        }
    }
    if resp.secondary_clicked()
        && let Some(ref h) = hovered_slice
        && let SunburstSegKind::Node(vid) = h.kind
    {
        out.menu_vid = Some(vid);
    }

    if let Some(ref h) = hovered_slice
        && h.d >= 0.5
    {
        let val = input.tooltip_value(h.size, matches!(h.kind, SunburstSegKind::Free));
        let hint = match h.kind {
            SunburstSegKind::Node(_) => h
                .path_hint
                .as_deref()
                .map(|s| format!(tr!(right_click_for_options_fmt), s = s)),
            SunburstSegKind::Aggregate { count, .. } => Some(format!(
                tr!(smaller_items_folded_together_fmt),
                count = count
            )),
            SunburstSegKind::Free => {
                matches!(unused, Unused::Disk(_)).then(|| tr!(available_volume_space).to_string())
            }
        };
        show_tooltip(resp, &h.label, &val, hint.as_deref(), theme);
    }

    if animator.order.len() <= 1 {
        let box_rect = Rect::from_center_size(geo.center, Vec2::new(220.0, 44.0));
        p.rect_filled(box_rect, cr(8.0), with_alpha(theme.surface, 0.85));
        text_center(
            &p,
            geo.center,
            if is_scanning {
                tr!(scanning)
            } else {
                tr!(no_items_in_this_view)
            },
            FontId::proportional(12.5),
            theme.text_dim,
        );
    }

    out
}

fn label_room(mid_r: f32, r_out: f32, span: f32, height: f32) -> f32 {
    let top = mid_r + height * 0.5;
    let inside_ring = 2.0 * (r_out * r_out - top * top).max(0.0).sqrt();
    inside_ring.min(mid_r * span * 0.86)
}

fn label_angle(mid: f32) -> f32 {
    let upside_down = (PI * 0.5..PI * 1.5).contains(&mid.rem_euclid(TAU));
    if upside_down { mid - PI } else { mid }
}

fn append_annular_sector(
    mesh: &mut Mesh,
    geo: &Geometry,
    r_in: f32,
    r_out: f32,
    a0: f32,
    a1: f32,
    color: Color32,
) {
    if r_out <= r_in || a1 <= a0 {
        return;
    }
    let span = (a1 - a0).min(TAU - 0.0001);
    let steps = (((span * r_out) / 2.0).ceil() as usize).clamp(4, 180);
    let base_idx = mesh.vertices.len() as u32;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = a0 + span * t;
        mesh.colored_vertex(geo.point(r_in, a), color);
        mesh.colored_vertex(geo.point(r_out, a), color);
    }
    for i in 0..steps as u32 {
        let v = base_idx + i * 2;
        mesh.add_triangle(v, v + 1, v + 2);
        mesh.add_triangle(v + 1, v + 3, v + 2);
    }
}

fn append_sector_seams(
    shapes: &mut Vec<Shape>,
    geo: &Geometry,
    r_in: f32,
    r_out: f32,
    a0: f32,
    a1: f32,
    stroke: Stroke,
) {
    let span = (a1 - a0).min(TAU - 0.0001);
    let steps = (((span * r_out) / 2.5).ceil() as usize).clamp(3, 96);
    let mut arc_pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let a = a0 + span * (i as f32 / steps as f32);
        arc_pts.push(geo.point(r_out, a));
    }
    shapes.push(Shape::line(arc_pts, stroke));
    shapes.push(Shape::line_segment(
        [geo.point(r_in, a0), geo.point(r_out, a0)],
        stroke,
    ));
}

fn paint_annular_outline(
    painter: &Painter,
    geo: &Geometry,
    r_in: f32,
    r_out: f32,
    a0: f32,
    a1: f32,
    stroke: Stroke,
) {
    let span = (a1 - a0).min(TAU - 0.0001);
    let steps = (((span * r_out) / 2.0).ceil() as usize).clamp(4, 180);
    let mut pts = Vec::with_capacity(steps * 2 + 4);
    for i in 0..=steps {
        let a = a0 + span * (i as f32 / steps as f32);
        pts.push(geo.point(r_out, a));
    }
    for i in (0..=steps).rev() {
        let a = a0 + span * (i as f32 / steps as f32);
        pts.push(geo.point(r_in, a));
    }
    pts.push(geo.point(r_out, a0));
    painter.add(Shape::line(pts, stroke));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::theme_for;
    use std::collections::BTreeMap;

    #[test]
    fn ring_labels_stay_inside_their_ring_and_upright() {
        let geo = Geometry::new(Pos2::ZERO, 200.0, 6.0);
        for depth in [1.0, 2.0] {
            let (r_in, r_out) = geo.radii(depth);
            let mid_r = (r_in + r_out) * 0.5;
            let half = label_room(mid_r, r_out, TAU, 11.0) * 0.5;
            let corner = Vec2::new(half, mid_r + 5.5).length();
            assert!(corner <= r_out + 0.01, "{corner} > {r_out}");
            assert!(mid_r - 5.5 >= r_in);
        }
        for step in 0..64 {
            let turn = label_angle(TAU * step as f32 / 64.0).rem_euclid(TAU);
            assert!(turn <= PI * 0.5 || turn >= PI * 1.5, "{turn}");
        }
    }

    #[test]
    fn test_layout_sunburst_folds_tiny_and_conserves_angles() {
        let mut nodes = vec![heft_core::tree::VirtualNode {
            id: 0,
            parent: None,
            children: vec![1, 2, 3, 4],
            label: "root".into(),
            address: "/".into(),
            size: 10_000,
            secondary_metric: 0.0,
            item_count: 4,
            kind: VirtualNodeKind::Root,
            color_key: "root".into(),
            path_hint: None,
            marks: BTreeMap::new(),
        }];
        let sizes = [6000u64, 3900, 60, 40];
        for (idx, sz) in sizes.iter().enumerate() {
            nodes.push(heft_core::tree::VirtualNode {
                id: idx + 1,
                parent: Some(0),
                children: vec![],
                label: format!("child_{idx}"),
                address: format!("/c{idx}"),
                size: *sz,
                secondary_metric: 0.0,
                item_count: 1,
                kind: VirtualNodeKind::Directory {
                    path: format!("/c{idx}"),
                },
                color_key: format!("c{idx}"),
                path_hint: None,
                marks: BTreeMap::new(),
            });
        }
        let vtree = VirtualTree {
            root: 0,
            nodes,
            unit_label: "Bytes".into(),
            unit: Default::default(),
        };
        let geo = Geometry::new(Pos2::new(200.0, 200.0), 180.0, 5.0);
        let theme = theme_for(ThemeKind::Hazelnut);
        let segs = layout_sunburst(&vtree, 0, &geo, 5, &theme, Unused::Hidden, None);
        assert!(segs.len() >= 3);
        let ring1_span: f32 = segs
            .iter()
            .filter(|s| s.depth == 1)
            .map(|s| s.a1 - s.a0)
            .sum();
        assert!((ring1_span - TAU).abs() < 0.15);

        let mut anim = SunburstAnimator::default();
        anim.set_target(&segs, true);
        let moving = anim.step(0.016, None);
        assert!(moving);
    }
}

use crate::sunburst::{FREE_KEY, address_key, group_key};
use crate::theme::{Theme, ThemeKind, lerp_color, lighten_capped, with_alpha};
use crate::tr;
use crate::widgets::{cr, paint_tooltip_card, truncate_text};
use egui::{self, Color32, CursorIcon, FontId, Key, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use heft_core::format::format_bytes;
use heft_core::tree::{VirtualNodeId, VirtualNodeKind, VirtualTree};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct TreemapOptions {
    pub max_depth: usize,
    pub padding_outer: f32,
    pub padding: f32,
    pub min_tile: f32,
    pub max_children: usize,
    pub header: f32,
    pub header_inner: f32,
}

impl Default for TreemapOptions {
    fn default() -> Self {
        Self {
            max_depth: 4,
            padding_outer: 3.0,
            padding: 1.5,
            min_tile: 8.0,
            max_children: 80,
            header: 20.0,
            header_inner: 15.0,
        }
    }
}

#[derive(Clone, Debug)]
pub enum TreemapTileKind {
    Node(VirtualNodeId),
    Others { count: usize },
    Free,
}

#[derive(Clone, Debug)]
pub struct TreemapTile {
    pub key: u64,
    pub kind: TreemapTileKind,
    pub rect: Rect,
    pub header_rect: Option<Rect>,
    pub depth: usize,
    pub color: Color32,
    pub size: u64,
    pub label: String,
    pub path_hint: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TileAnim {
    pub tile: TreemapTile,
    pub rect: Rect,
    pub color: Color32,
    pub alpha: f32,
    pub hover: f32,
    pub alive: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct TreemapSig {
    tree_version: u64,
    focus_vid: VirtualNodeId,
    rect: [i32; 4],
    theme: ThemeKind,
    free_bytes: u64,
}

#[derive(Clone, Debug, Default)]
pub struct TreemapAnimator {
    pub anims: HashMap<u64, TileAnim>,
    pub order: Vec<u64>,
    pub settled: bool,
    sig: Option<TreemapSig>,
}

impl TreemapAnimator {
    pub fn reset(&mut self) {
        self.anims.clear();
        self.order.clear();
        self.settled = false;
        self.sig = None;
    }

    pub fn set_target(&mut self, tiles: Vec<TreemapTile>) {
        for a in self.anims.values_mut() {
            a.alive = false;
        }
        self.order.clear();
        for t in tiles {
            let key = t.key;
            self.order.push(key);
            match self.anims.get_mut(&key) {
                Some(a) => {
                    a.alive = true;
                    a.tile = t;
                }
                None => {
                    let start = Rect::from_center_size(t.rect.center(), t.rect.size() * 0.65);
                    self.anims.insert(
                        key,
                        TileAnim {
                            rect: start,
                            color: t.color,
                            alpha: 0.0,
                            hover: 0.0,
                            alive: true,
                            tile: t,
                        },
                    );
                }
            }
        }
        self.settled = false;
    }

    pub fn step(&mut self, dt: f32, hovered_key: Option<u64>) -> bool {
        let k = 1.0 - (-dt * 12.0).exp();
        let kh = 1.0 - (-dt * 18.0).exp();
        let mut moving = false;
        self.anims.retain(|_, a| a.alive || a.alpha > 0.01);

        for a in self.anims.values_mut() {
            let h_target = if Some(a.tile.key) == hovered_key {
                1.0
            } else {
                0.0
            };
            a.hover += (h_target - a.hover) * kh;
            if a.alive {
                let target_r = a.tile.rect;
                a.rect = lerp_rect(a.rect, target_r, k);
                a.color = lerp_color(a.color, a.tile.color, k);
                a.alpha += (1.0 - a.alpha) * k;
                if (a.rect.left() - target_r.left()).abs() > 0.4
                    || (a.rect.top() - target_r.top()).abs() > 0.4
                    || (a.rect.width() - target_r.width()).abs() > 0.4
                    || (a.rect.height() - target_r.height()).abs() > 0.4
                    || a.alpha < 0.99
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
}

fn lerp_rect(a: Rect, b: Rect, k: f32) -> Rect {
    Rect::from_min_max(a.min + (b.min - a.min) * k, a.max + (b.max - a.max) * k)
}

pub fn squarify(areas: &[f32], rect: Rect) -> Vec<Rect> {
    let mut out = Vec::with_capacity(areas.len());
    let mut r = rect;
    let mut i = 0usize;
    while i < areas.len() {
        let short = r.width().min(r.height()).max(1e-3);
        let worst = |row: &[f32]| -> f32 {
            let s: f32 = row.iter().sum();
            if s <= 1e-6 {
                return f32::MAX;
            }
            let (mx, mn) = row
                .iter()
                .fold((0f32, f32::MAX), |(a, b), v| (a.max(*v), b.min(*v)));
            ((short * short * mx) / (s * s)).max((s * s) / (short * short * mn.max(1e-6)))
        };
        let mut j = i + 1;
        while j < areas.len() && worst(&areas[i..j + 1]) <= worst(&areas[i..j]) {
            j += 1;
        }
        let row = &areas[i..j];
        let s: f32 = row.iter().sum();
        if r.width() >= r.height() {
            let w = (s / r.height().max(1e-3)).min(r.width());
            let mut y = r.top();
            for a in row {
                let h = (a / w.max(1e-3)).min((r.bottom() - y).max(0.0));
                out.push(Rect::from_min_size(Pos2::new(r.left(), y), Vec2::new(w, h)));
                y += h;
            }
            r = Rect::from_min_max(Pos2::new(r.left() + w, r.top()), r.max);
        } else {
            let h = (s / r.width().max(1e-3)).min(r.height());
            let mut x = r.left();
            for a in row {
                let w = (a / h.max(1e-3)).min((r.right() - x).max(0.0));
                out.push(Rect::from_min_size(Pos2::new(x, r.top()), Vec2::new(w, h)));
                x += w;
            }
            r = Rect::from_min_max(Pos2::new(r.left(), r.top() + h), r.max);
        }
        i = j;
    }
    out
}

pub fn layout_treemap(
    vtree: &VirtualTree,
    focus_vid: VirtualNodeId,
    area: Rect,
    opts: &TreemapOptions,
    theme: &Theme,
    free_bytes: u64,
) -> Vec<TreemapTile> {
    let mut tiles = Vec::with_capacity(256);
    let Some(focus) = vtree.get(focus_vid) else {
        return tiles;
    };
    if focus.size == 0 || area.width() < 8.0 || area.height() < 8.0 {
        return tiles;
    }

    let mut content_rect = area;
    if free_bytes > 0 {
        let total = focus.size.saturating_add(free_bytes);
        let frac = free_bytes as f32 / total as f32;
        if area.width() >= area.height() {
            let w = area.width() * (1.0 - frac);
            let free_r = Rect::from_min_max(Pos2::new(area.left() + w, area.top()), area.max);
            content_rect = Rect::from_min_size(area.min, Vec2::new(w, area.height()));
            tiles.push(TreemapTile {
                key: FREE_KEY,
                kind: TreemapTileKind::Free,
                rect: free_r,
                header_rect: None,
                depth: 0,
                color: lerp_color(theme.bg_top, theme.text_faint, 0.28),
                size: free_bytes,
                label: tr!(free_space).to_string(),
                path_hint: None,
            });
        } else {
            let h = area.height() * (1.0 - frac);
            let free_r = Rect::from_min_max(Pos2::new(area.left(), area.top() + h), area.max);
            content_rect = Rect::from_min_size(area.min, Vec2::new(area.width(), h));
            tiles.push(TreemapTile {
                key: FREE_KEY,
                kind: TreemapTileKind::Free,
                rect: free_r,
                header_rect: None,
                depth: 0,
                color: lerp_color(theme.bg_top, theme.text_faint, 0.28),
                size: free_bytes,
                label: tr!(free_space).to_string(),
                path_hint: None,
            });
        }
    }

    let kids = vtree.children_of(focus_vid);
    let mut stack: Vec<(&[VirtualNodeId], VirtualNodeId, u64, Rect, usize)> =
        vec![(kids, focus_vid, focus.size, content_rect, 0)];

    while let Some((items, parent_vid, parent_size, rect, depth)) = stack.pop() {
        if items.is_empty() || parent_size == 0 {
            continue;
        }
        let pad = if depth == 0 {
            opts.padding_outer
        } else {
            opts.padding
        };
        let inner = rect.shrink(pad);
        if inner.width() < opts.min_tile || inner.height() < opts.min_tile {
            continue;
        }

        let mut visible: Vec<(VirtualNodeId, u64)> = Vec::new();
        let mut others_size = 0u64;
        let mut others_count = 0usize;

        let total_area = inner.width() * inner.height();
        for (idx, &cid) in items.iter().enumerate() {
            let Some(node) = vtree.get(cid) else { continue };
            if node.size == 0 {
                continue;
            }
            let est_area = total_area * (node.size as f64 / parent_size as f64) as f32;
            if idx < opts.max_children && est_area >= opts.min_tile * opts.min_tile {
                visible.push((cid, node.size));
            } else {
                others_size = others_size.saturating_add(node.size);
                others_count += 1;
            }
        }

        let mut raw_sizes: Vec<u64> = visible.iter().map(|(_, s)| *s).collect();
        if others_size > 0 {
            raw_sizes.push(others_size);
        }
        let sum_sizes: u64 = raw_sizes.iter().sum::<u64>().max(1);
        let areas: Vec<f32> = raw_sizes
            .iter()
            .map(|&s| total_area * (s as f64 / sum_sizes as f64) as f32)
            .collect();
        let rects = squarify(&areas, inner);
        let parent_addr = vtree.get(parent_vid).map_or("", |n| n.address.as_str());

        for (idx, tile_rect) in rects.into_iter().enumerate() {
            let tile_rect = tile_rect.shrink(0.75);
            if tile_rect.width() < 2.0 || tile_rect.height() < 2.0 {
                continue;
            }
            if idx < visible.len() {
                let (cid, sz) = visible[idx];
                let node = &vtree.nodes[cid];
                let hdr_h = if depth == 0 {
                    opts.header
                } else {
                    opts.header_inner
                };
                let subdivide = depth + 1 < opts.max_depth
                    && !node.children.is_empty()
                    && tile_rect.width() > 48.0
                    && tile_rect.height() > hdr_h + 24.0;
                let header_rect = if subdivide {
                    Some(Rect::from_min_size(
                        tile_rect.min,
                        Vec2::new(tile_rect.width(), hdr_h),
                    ))
                } else {
                    None
                };

                let color = if node.label.starts_with("Unmarked")
                    || matches!(node.kind, VirtualNodeKind::OtherFiles)
                {
                    theme.aggregate_color()
                } else {
                    theme.key_color(&node.color_key, depth)
                };

                tiles.push(TreemapTile {
                    key: address_key(&node.address),
                    kind: TreemapTileKind::Node(cid),
                    rect: tile_rect,
                    header_rect,
                    depth,
                    color,
                    size: sz,
                    label: node.label.clone(),
                    path_hint: node.path_hint.clone(),
                });

                if let Some(hr) = header_rect {
                    let body =
                        Rect::from_min_max(Pos2::new(tile_rect.left(), hr.bottom()), tile_rect.max);
                    stack.push((&node.children, cid, sz, body, depth + 1));
                }
            } else {
                tiles.push(TreemapTile {
                    key: group_key(parent_addr, visible.len()),
                    kind: TreemapTileKind::Others {
                        count: others_count,
                    },
                    rect: tile_rect,
                    header_rect: None,
                    depth,
                    color: theme.aggregate_color(),
                    size: others_size,
                    label: format!(tr!(others_fmt), others_count = others_count),
                    path_hint: None,
                });
            }
        }
    }

    tiles
}

#[derive(Default, Debug)]
pub struct TreemapInteraction {
    pub clicked_vid: Option<VirtualNodeId>,
    pub hovered_vid: Option<VirtualNodeId>,
    pub focused_vid: Option<VirtualNodeId>,
    pub collect_vid: Option<VirtualNodeId>,
    pub go_up: bool,
    pub focus_idx: usize,
}

pub fn paint_treemap(
    ui: &mut Ui,
    input: crate::sunburst::TreeView<'_>,
    animator: &mut TreemapAnimator,
    focus_idx: usize,
    theme: &Theme,
) -> TreemapInteraction {
    let crate::sunburst::TreeView {
        vtree,
        tree_version,
        focus_vid,
        selected_vid,
        free_bytes,
        is_scanning,
    } = input;
    let mut out = TreemapInteraction {
        focus_idx,
        ..Default::default()
    };
    let avail = ui.available_size();
    let (rect, resp) = ui.allocate_exact_size(avail, Sense::click());
    let inner_area = rect.shrink(4.0);

    let sig = TreemapSig {
        tree_version,
        focus_vid,
        rect: [
            inner_area.left().round() as i32,
            inner_area.top().round() as i32,
            inner_area.width().round() as i32,
            inner_area.height().round() as i32,
        ],
        theme: theme.kind,
        free_bytes,
    };
    if animator.sig.as_ref() != Some(&sig) {
        let tiles = layout_treemap(
            vtree,
            focus_vid,
            inner_area,
            &TreemapOptions::default(),
            theme,
            free_bytes,
        );
        animator.set_target(tiles);
        animator.sig = Some(sig);
    }

    let top_children = vtree.children_of(focus_vid);
    if !top_children.is_empty() && !ui.ctx().egui_wants_keyboard_input() {
        ui.input(|i| {
            if i.key_pressed(Key::ArrowRight)
                || i.key_pressed(Key::ArrowDown)
                || i.key_pressed(Key::J)
                || i.key_pressed(Key::L)
            {
                out.focus_idx = (out.focus_idx + 1) % top_children.len();
                out.focused_vid = Some(top_children[out.focus_idx]);
            } else if i.key_pressed(Key::ArrowLeft)
                || i.key_pressed(Key::ArrowUp)
                || i.key_pressed(Key::K)
                || i.key_pressed(Key::H)
            {
                out.focus_idx = out
                    .focus_idx
                    .checked_sub(1)
                    .unwrap_or(top_children.len() - 1);
                out.focused_vid = Some(top_children[out.focus_idx]);
            } else if i.key_pressed(Key::Enter) {
                out.clicked_vid = Some(top_children[out.focus_idx.min(top_children.len() - 1)]);
            } else if i.key_pressed(Key::Backspace) || i.key_pressed(Key::Escape) {
                out.go_up = true;
            } else if i.key_pressed(Key::Space) {
                out.collect_vid = Some(top_children[out.focus_idx.min(top_children.len() - 1)]);
            }
        });
    }

    let kb_focus_vid = top_children.get(out.focus_idx).copied();
    let pointer = resp.hover_pos();

    let mut hovered_key: Option<u64> = None;
    if let Some(pos) = pointer {
        for &key in animator.order.iter().rev() {
            if let Some(a) = animator.anims.get(&key)
                && a.alive
                && a.rect.contains(pos)
            {
                let hit_hdr = a.tile.header_rect.is_some_and(|hr| hr.contains(pos));
                if hit_hdr || a.tile.header_rect.is_none() {
                    hovered_key = Some(key);
                    break;
                }
            }
        }
    }

    let dt = ui.input(|i| i.stable_dt.clamp(0.001, 0.05));
    let moving = animator.step(dt, hovered_key);
    if moving || is_scanning {
        ui.ctx().request_repaint();
    }

    let hovered_tile = hovered_key
        .and_then(|k| animator.anims.get(&k))
        .map(|a| a.tile.clone());
    if let Some(ref ht) = hovered_tile
        && let TreemapTileKind::Node(vid) = ht.kind
    {
        out.hovered_vid = Some(vid);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let p = ui.painter_at(rect);
    p.rect_filled(rect, cr(8.0), theme.bg_bottom);

    for &key in &animator.order {
        let Some(anim) = animator.anims.get(&key) else {
            continue;
        };
        if anim.alpha <= 0.01 || anim.rect.width() < 2.0 || anim.rect.height() < 2.0 {
            continue;
        }
        let tile = &anim.tile;
        let is_hovered = hovered_key == Some(key);
        let is_selected = match tile.kind {
            TreemapTileKind::Node(vid) => selected_vid == Some(vid) || kb_focus_vid == Some(vid),
            _ => false,
        };

        let base_fill = if tile.header_rect.is_some() {
            with_alpha(anim.color, 0.25 * anim.alpha)
        } else {
            with_alpha(anim.color, anim.alpha)
        };
        let fill = if anim.hover > 0.01 {
            let hovered_col = if theme.dark {
                lighten_capped(anim.color, 0.07, 0.68)
            } else {
                lighten_capped(anim.color, -0.06, 0.66)
            };
            lerp_color(base_fill, with_alpha(hovered_col, anim.alpha), anim.hover)
        } else {
            base_fill
        };

        p.rect_filled(anim.rect, cr(4.0), fill);
        let border_col = if is_hovered {
            with_alpha(theme.text, 0.92)
        } else if is_selected {
            theme.accent
        } else {
            with_alpha(theme.bg_bottom, 0.72 * anim.alpha)
        };
        p.rect_stroke(
            anim.rect,
            cr(4.0),
            Stroke::new(
                if is_hovered || is_selected {
                    1.5_f32
                } else {
                    1.0_f32
                },
                border_col,
            ),
            egui::StrokeKind::Inside,
        );

        let fg = if theme.dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, (240.0 * anim.alpha) as u8)
        } else if tile.header_rect.is_some() {
            with_alpha(theme.text, anim.alpha)
        } else {
            Color32::from_rgba_unmultiplied(16, 20, 28, (240.0 * anim.alpha) as u8)
        };

        if let Some(hdr) = tile.header_rect {
            let hdr_anim = Rect::from_min_size(
                anim.rect.min,
                Vec2::new(anim.rect.width(), hdr.height().min(anim.rect.height())),
            );
            p.rect_filled(
                hdr_anim,
                cr(3.0),
                with_alpha(
                    anim.color,
                    (if theme.dark { 0.65 } else { 0.45 }) * anim.alpha,
                ),
            );
            let font = FontId::proportional(11.0);
            let val = if vtree.is_byte_unit {
                format_bytes(tile.size)
            } else {
                format!("{:.1}%", tile.size as f64 / 100.0)
            };
            let title = truncate_text(
                &p,
                &format!("{} · {val}", tile.label),
                &font,
                hdr_anim.width() - 10.0,
            );
            if !title.is_empty() {
                p.text(
                    Pos2::new(hdr_anim.left() + 6.0, hdr_anim.center().y),
                    egui::Align2::LEFT_CENTER,
                    title,
                    font,
                    fg,
                );
            }
        } else if anim.rect.width() > 38.0 && anim.rect.height() > 18.0 {
            let font = FontId::proportional(11.5);
            let lbl = truncate_text(&p, &tile.label, &font, anim.rect.width() - 10.0);
            if !lbl.is_empty() {
                p.text(
                    Pos2::new(anim.rect.left() + 6.0, anim.rect.top() + 5.0),
                    egui::Align2::LEFT_TOP,
                    lbl,
                    font,
                    fg,
                );
            }
            if anim.rect.height() > 34.0 {
                let sz_font = FontId::proportional(10.5);
                let val = if vtree.is_byte_unit {
                    format_bytes(tile.size)
                } else {
                    format!("{:.1}%", tile.size as f64 / 100.0)
                };
                let sz_txt = truncate_text(&p, &val, &sz_font, anim.rect.width() - 10.0);
                if !sz_txt.is_empty() {
                    p.text(
                        Pos2::new(anim.rect.left() + 6.0, anim.rect.top() + 20.0),
                        egui::Align2::LEFT_TOP,
                        sz_txt,
                        sz_font,
                        with_alpha(fg, 0.8),
                    );
                }
            }
        }
    }

    if resp.clicked()
        && let Some(ref ht) = hovered_tile
        && let TreemapTileKind::Node(vid) = ht.kind
    {
        out.clicked_vid = Some(vid);
    }
    if resp.secondary_clicked()
        && let Some(ref ht) = hovered_tile
        && let TreemapTileKind::Node(vid) = ht.kind
    {
        out.collect_vid = Some(vid);
    }

    if let (Some(pos), Some(ref ht)) = (pointer, hovered_tile) {
        let total = vtree.get(focus_vid).map_or(1, |n| n.size).max(1);
        let pct = (ht.size as f64 / total as f64) * 100.0;
        let val = if vtree.is_byte_unit {
            format!("{} ({pct:.1}%)", format_bytes(ht.size))
        } else {
            format!(tr!(cpu_fmt_9), ht.size as f64 / 100.0, pct = pct)
        };
        let hint = ht
            .path_hint
            .as_deref()
            .map(|s| format!(tr!(right_click_to_stage_fmt), s = s));
        paint_tooltip_card(&p, pos, rect, &ht.label, &val, hint.as_deref(), theme);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::theme_for;
    use std::collections::BTreeMap;

    #[test]
    fn test_squarify_conserves_area_and_treemap_headers_dont_overlap() {
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0));
        let total = area.width() * area.height();
        let rects = squarify(&[total * 0.5, total * 0.3, total * 0.2], area);
        assert_eq!(rects.len(), 3);
        let sum: f32 = rects.iter().map(|r| r.width() * r.height()).sum();
        assert!((sum - total).abs() < 1.0);

        let nodes = vec![
            heft_core::tree::VirtualNode {
                id: 0,
                parent: None,
                children: vec![1, 2],
                label: "root".into(),
                address: "/".into(),
                size: 1000,
                secondary_metric: 0.0,
                item_count: 2,
                kind: VirtualNodeKind::Root,
                color_key: "root".into(),
                path_hint: None,
                marks: BTreeMap::new(),
                has_more_children: false,
            },
            heft_core::tree::VirtualNode {
                id: 1,
                parent: Some(0),
                children: vec![3],
                label: "dir".into(),
                address: "/dir".into(),
                size: 700,
                secondary_metric: 0.0,
                item_count: 1,
                kind: VirtualNodeKind::Directory {
                    path: "/dir".into(),
                },
                color_key: "dir".into(),
                path_hint: None,
                marks: BTreeMap::new(),
                has_more_children: false,
            },
            heft_core::tree::VirtualNode {
                id: 2,
                parent: Some(0),
                children: vec![],
                label: "file".into(),
                address: "/file".into(),
                size: 300,
                secondary_metric: 0.0,
                item_count: 1,
                kind: VirtualNodeKind::File {
                    path: "/file".into(),
                },
                color_key: "file".into(),
                path_hint: None,
                marks: BTreeMap::new(),
                has_more_children: false,
            },
            heft_core::tree::VirtualNode {
                id: 3,
                parent: Some(1),
                children: vec![],
                label: "nested".into(),
                address: "/dir/nested".into(),
                size: 700,
                secondary_metric: 0.0,
                item_count: 1,
                kind: VirtualNodeKind::File {
                    path: "/dir/nested".into(),
                },
                color_key: "nested".into(),
                path_hint: None,
                marks: BTreeMap::new(),
                has_more_children: false,
            },
        ];
        let vtree = VirtualTree {
            root: 0,
            nodes,
            unit_label: "Bytes".into(),
            is_byte_unit: true,
        };
        let theme = theme_for(ThemeKind::Obsidian);
        let tiles = layout_treemap(&vtree, 0, area, &TreemapOptions::default(), &theme, 0);
        let dir_tile = tiles.iter().find(|t| t.label == "dir").unwrap();
        let nested_tile = tiles.iter().find(|t| t.label == "nested").unwrap();
        if let Some(hdr) = dir_tile.header_rect {
            assert!(nested_tile.rect.top() >= hdr.bottom());
        }

        let mut anim = TreemapAnimator::default();
        anim.set_target(tiles);
        assert!(anim.step(0.016, None));
    }
}

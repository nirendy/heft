use crate::theme::Theme;
use egui::Ui;
pub use explorer::{Explorer, ExplorerRow, ExplorerSort};
use heft_core::tree::{VirtualNodeId, VirtualTree};
pub use sunburst::SunburstAnimator;
pub use treemap::TreemapAnimator;

pub struct TreeView<'a> {
    pub vtree: &'a VirtualTree,
    pub tree_version: u64,
    pub focus_vid: VirtualNodeId,
    pub selected_vid: Option<VirtualNodeId>,
    pub free_bytes: u64,
    pub is_scanning: bool,
    pub takes_keys: bool,
    pub change_shares: Option<&'a [f32]>,
}

pub enum TreeRenderer<'a> {
    Explorer(Explorer<'a>),
    Sunburst(&'a mut SunburstAnimator, &'a mut Option<u64>),
    Treemap(&'a mut TreemapAnimator, &'a mut usize),
}

#[derive(Default, Debug)]
pub struct TreeInteraction {
    pub clicked_vid: Option<VirtualNodeId>,
    pub hovered_vid: Option<VirtualNodeId>,
    pub focused_vid: Option<VirtualNodeId>,
    pub collect_vid: Option<VirtualNodeId>,
    pub menu_vid: Option<VirtualNodeId>,
    pub go_up: bool,
}

impl TreeView<'_> {
    pub fn show(self, ui: &mut Ui, renderer: TreeRenderer<'_>, theme: &Theme) -> TreeInteraction {
        match renderer {
            TreeRenderer::Explorer(explorer) => explorer.show(ui, self, theme),
            TreeRenderer::Sunburst(anim, hover) => sunburst::paint(ui, self, anim, hover, theme),
            TreeRenderer::Treemap(anim, focus) => treemap::paint(ui, self, anim, focus, theme),
        }
    }
}

mod explorer;
mod sunburst;
mod treemap;

const FREE_KEY: u64 = u64::MAX - 1;
const GROUP_FLAG: u64 = 1 << 40;

pub fn address_key(addr: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in addr.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h & !GROUP_FLAG
}

fn group_key(parent_addr: &str, skip: usize) -> u64 {
    let base = address_key(parent_addr) & ((1u64 << 40) - 1);
    GROUP_FLAG | ((skip as u64 & 0x3fffff) << 41) | base
}

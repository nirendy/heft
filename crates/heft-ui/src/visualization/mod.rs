use crate::Navigation;
use crate::theme::Theme;
use egui::{Response, RichText, Ui};
use heft_core::tree::{VirtualNode, VirtualNodeId, VirtualNodeKind, VirtualTree};
pub use sankey::SankeyAnimator;
pub use sunburst::SunburstAnimator;
pub use treemap::TreemapAnimator;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Unused {
    #[default]
    Hidden,
    Disk(u64),
    Memory(u64),
    Cpu {
        idle_pct_hundredths: u64,
        cores: u64,
    },
}

impl Unused {
    fn amount(self) -> u64 {
        match self {
            Self::Hidden => 0,
            Self::Memory(bytes) | Self::Disk(bytes) => bytes,
            Self::Cpu {
                idle_pct_hundredths,
                cores,
            } => idle_pct_hundredths.saturating_mul(cores),
        }
    }

    fn busy(self) -> Option<u64> {
        match self {
            Self::Cpu {
                idle_pct_hundredths,
                ..
            } => Some(10_000u64.saturating_sub(idle_pct_hundredths)),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Hidden => "",
            Self::Disk(_) => crate::tr!(free_space),
            Self::Memory(_) => crate::tr!(available_ram),
            Self::Cpu { .. } => crate::tr!(idle_cpu),
        }
    }

    fn value(self) -> String {
        match self {
            Self::Cpu {
                idle_pct_hundredths,
                ..
            } => heft_core::AmountUnit::CpuHundredths.format(idle_pct_hundredths),
            _ => heft_core::format::format_bytes(self.amount()),
        }
    }

    pub fn toggle(self, ui: &mut Ui, show: &mut bool, theme: &Theme) -> Option<Response> {
        let label = match self {
            Self::Disk(_) => crate::tr!(show_free_space),
            Self::Memory(_) => crate::tr!(show_available_memory),
            Self::Cpu { .. } => crate::tr!(show_idle_cpu),
            Self::Hidden => return None,
        };
        Some(
            ui.horizontal(|ui| {
                let response = ui.checkbox(show, label);
                if ui.available_width() >= 74.0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(self.value()).color(theme.text_dim));
                    });
                }
                match self {
                    Self::Cpu { .. } => response.on_hover_text(crate::tr!(idle_hint)),
                    Self::Memory(_) => response.on_hover_text(crate::tr!(memory_hint)),
                    _ => response,
                }
            })
            .inner,
        )
    }
}

pub struct TreeView<'a> {
    pub vtree: &'a VirtualTree,
    pub tree_version: u64,
    pub focus_vid: VirtualNodeId,
    pub can_go_up: bool,
    pub selected_vid: Option<VirtualNodeId>,
    pub unused: Unused,
    pub is_scanning: bool,
    pub takes_keys: bool,
    pub change_shares: Option<&'a [f32]>,
}

pub enum TreeRenderer<'a> {
    Sunburst(&'a mut SunburstAnimator, Option<u64>),
    Treemap(&'a mut TreemapAnimator),
    Sankey(&'a mut SankeyAnimator, Option<u64>),
}

#[derive(Default, Debug)]
pub struct TreeInteraction {
    pub clicked_vid: Option<VirtualNodeId>,
    pub hovered_vid: Option<VirtualNodeId>,
    pub focused_vid: Option<VirtualNodeId>,
    pub menu_vid: Option<VirtualNodeId>,
    pub go_up: bool,
    pub clear_selection: bool,
    pub open_file: Option<VirtualNodeId>,
}

impl TreeView<'_> {
    fn whole(&self) -> u64 {
        self.vtree
            .get(self.focus_vid)
            .map_or(0, |node| node.size)
            .saturating_add(self.unused.amount())
    }

    fn tooltip_value(&self, size: u64, unused: bool) -> String {
        let total = self.whole().max(1);
        let pct = size as f64 / total as f64 * 100.0;
        let value = if unused {
            self.unused.value()
        } else {
            self.vtree.unit.format(size)
        };
        if self.unused.amount() > 0 {
            format!(crate::tr!(chart_share_fmt), value = value, pct = pct)
        } else {
            format!("{value} ({pct:.1}%)")
        }
    }

    pub fn show(self, ui: &mut Ui, renderer: TreeRenderer<'_>, theme: &Theme) -> TreeInteraction {
        let mut interaction = TreeInteraction::default();
        if self.takes_keys {
            self.navigate(ui, &mut interaction);
        }
        match renderer {
            TreeRenderer::Sunburst(anim, hover) => {
                sunburst::paint(ui, self, anim, hover, theme, interaction)
            }
            TreeRenderer::Treemap(anim) => treemap::paint(ui, self, anim, theme, interaction),
            TreeRenderer::Sankey(anim, hover) => {
                sankey::paint(ui, self, anim, hover, theme, interaction)
            }
        }
    }

    fn navigate(&self, ui: &Ui, out: &mut TreeInteraction) {
        if !ui.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
        }) {
            return;
        }
        let drawn = self
            .vtree
            .children_of(self.focus_vid)
            .iter()
            .copied()
            .filter(|&id| self.vtree.nodes[id].size > 0);
        let current = self
            .selected_vid
            .and_then(|selected| drawn.clone().position(|id| id == selected));
        match Navigation::read(ui, current, drawn.clone().count()) {
            Some(Navigation::Parent) => out.go_up = self.can_go_up,
            Some(Navigation::Clear) => out.clear_selection = true,
            Some(Navigation::Select(index)) => out.focused_vid = drawn.into_iter().nth(index),
            Some(command @ (Navigation::Enter | Navigation::Open)) => {
                let Some(id) = self.selected_vid.filter(|&id| id != self.focus_vid) else {
                    return;
                };
                match self.vtree.nodes[id].kind {
                    VirtualNodeKind::File { .. } if command == Navigation::Open => {
                        out.open_file = Some(id)
                    }
                    VirtualNodeKind::Directory { .. }
                    | VirtualNodeKind::DimensionBucket { .. }
                    | VirtualNodeKind::ProcessFamily { .. }
                    | VirtualNodeKind::ProcessGroup { .. } => out.clicked_vid = Some(id),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

mod sankey;
mod sunburst;
mod treemap;

const TOOLTIP_WIDTH: f32 = 340.0;

fn show_tooltip(chart: Response, title: &str, size: &str, detail: Option<&str>, theme: &Theme) {
    if egui::Popup::is_any_open(&chart.ctx) {
        return;
    }
    egui::Tooltip::for_widget(&chart)
        .at_pointer()
        .gap(12.0)
        .show(|ui| {
            ui.set_max_width(TOOLTIP_WIDTH);
            ui.label(RichText::new(title).size(12.5).color(theme.text));
            ui.label(RichText::new(size).size(11.5).color(theme.accent));
            if let Some(detail) = detail {
                ui.label(RichText::new(detail).size(11.5).color(theme.text_dim));
            }
        });
}

struct SiblingOrder(std::collections::HashMap<u64, usize>);

impl SiblingOrder {
    fn new(previous: &[u64]) -> Self {
        Self(
            previous
                .iter()
                .copied()
                .enumerate()
                .map(|(i, key)| (key, i))
                .collect(),
        )
    }

    fn restore(&self, tree: &VirtualTree, visible: &mut [VirtualNodeId]) {
        if visible.len() > 1 && !self.0.is_empty() {
            visible.sort_by_cached_key(|&id| {
                let key = address_key(&tree.nodes[id].address);
                self.0.get(&key).copied().unwrap_or(usize::MAX)
            });
        }
    }
}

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

fn group_key(parent_addr: &str) -> u64 {
    GROUP_FLAG | address_key(parent_addr)
}

fn node_color(
    theme: &Theme,
    node: &VirtualNode,
    depth: usize,
    shares: Option<&[f32]>,
) -> egui::Color32 {
    if let Some(&share) = shares.and_then(|values| values.get(node.id)) {
        theme.change_color(share)
    } else if node.label.starts_with("Unmarked") || matches!(node.kind, VirtualNodeKind::OtherFiles)
    {
        theme.aggregate_color()
    } else {
        theme.key_color(&node.color_key, depth)
    }
}

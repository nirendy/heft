use clap::Args;
use heft_core::format::{collapse_home, format_bytes, format_bytes_signed};
use heft_core::tree::{VirtualNode, VirtualNodeId, VirtualNodeKind, VirtualTree};

const DOMINANT_SHARE: f64 = 0.9;
const LOOKAHEAD: usize = 4;

#[derive(Args, Debug)]
pub(super) struct TreeArgs {
    #[arg(
        long,
        help = "Levels to show, lens levels included [default: one level of paths below the lens, or 2 without a lens]"
    )]
    depth: Option<usize>,
    #[arg(long, default_value_t = 10, help = "Rows to show per group")]
    top: usize,
    #[arg(
        long,
        value_name = "PCT",
        default_value_t = 1.0,
        help = "Fold rows below this share of the total; 0 shows all"
    )]
    min_pct: f64,
}

impl TreeArgs {
    fn levels(&self, lenses: usize) -> usize {
        self.depth
            .unwrap_or(if lenses == 0 { 2 } else { lenses + 1 })
            .max(1)
    }

    pub(super) fn path_levels(&self, lenses: usize, json: bool) -> usize {
        let shown = self.levels(lenses).saturating_sub(lenses).max(1);
        if json { shown } else { shown + LOOKAHEAD }
    }

    pub(super) fn print(&self, tree: &VirtualTree, lenses: usize) {
        let home = dirs::home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let printer = Printer {
            tree,
            home,
            total: tree.nodes[tree.root].size.max(1) as f64,
            levels: self.levels(lenses),
            top: self.top,
            min_pct: self.min_pct,
        };
        printer.children(tree.root, 0, None);
    }
}

pub(super) fn shortlist(items: &[&str]) -> String {
    const SHOWN: usize = 16;
    let mut text = items[..items.len().min(SHOWN)].join(", ");
    if items.len() > SHOWN {
        text.push_str(&format!(", … {} more", items.len() - SHOWN));
    }
    if text.is_empty() { "none".into() } else { text }
}

struct Printer<'a> {
    tree: &'a VirtualTree,
    home: String,
    total: f64,
    levels: usize,
    top: usize,
    min_pct: f64,
}

impl Printer<'_> {
    fn amount(&self, node: &VirtualNode) -> String {
        let delta = node.marks.get("delta").and_then(|d| d.parse::<i64>().ok());
        match (self.tree.is_byte_unit, delta) {
            (true, None) => format_bytes(node.size),
            (true, Some(delta)) => format_bytes_signed(delta),
            (false, None) => format!("{:.1}%", node.size as f64 / 100.0),
            (false, Some(delta)) => format!("{:+.1}%", delta as f64 / 100.0),
        }
    }

    fn dominant_descendant(&self, mut id: VirtualNodeId) -> VirtualNodeId {
        while let Some(&child) = self.tree.children_of(id).first() {
            let (node, next) = (&self.tree.nodes[id], &self.tree.nodes[child]);
            let nested = matches!(node.kind, VirtualNodeKind::Directory { .. })
                && matches!(next.kind, VirtualNodeKind::Directory { .. });
            if !nested || (next.size as f64) < node.size as f64 * DOMINANT_SHARE {
                break;
            }
            id = child;
        }
        id
    }

    fn label(&self, node: &VirtualNode, parent_path: Option<&str>) -> String {
        match (&node.kind, &node.path_hint) {
            (VirtualNodeKind::Directory { .. } | VirtualNodeKind::File { .. }, Some(path)) => {
                parent_path
                    .and_then(|parent| path.strip_prefix(parent)?.strip_prefix('/'))
                    .map_or_else(|| collapse_home(path, &self.home), str::to_string)
            }
            _ => node.label.clone(),
        }
    }

    fn children(&self, id: VirtualNodeId, level: usize, parent_path: Option<&str>) {
        if level >= self.levels {
            return;
        }
        let indent = "  ".repeat(level);
        let children = self.tree.children_of(id);
        let share = |id: VirtualNodeId| self.tree.nodes[id].size as f64 / self.total * 100.0;
        let shown = children
            .iter()
            .take(self.top)
            .take_while(|&&id| share(id) >= self.min_pct)
            .count();
        let shown = if shown + 1 == children.len() {
            children.len()
        } else {
            shown
        };
        for &child in &children[..shown] {
            let node = &self.tree.nodes[child];
            let target = &self.tree.nodes[self.dominant_descendant(child)];
            let aside = node.size.saturating_sub(target.size);
            let note = if aside as f64 / self.total * 100.0 >= self.min_pct.max(0.1)
                && !node.marks.contains_key("delta")
            {
                format!("  (+{} beside it)", format_bytes(aside))
            } else {
                String::new()
            };
            out!(
                "{indent}{:>9} {:>3.0}%  {}{note}",
                self.amount(node),
                share(child),
                self.label(target, parent_path)
            );
            let path = match target.kind {
                VirtualNodeKind::Directory { .. } => target.path_hint.as_deref(),
                _ => None,
            };
            self.children(target.id, level + 1, path);
        }
        let hidden = &children[shown..];
        if !hidden.is_empty() {
            let size: u64 = hidden.iter().map(|&id| self.tree.nodes[id].size).sum();
            let amount = if self.tree.is_byte_unit {
                format_bytes(size)
            } else {
                format!("{:.1}%", size as f64 / 100.0)
            };
            out!(
                "{indent}{amount:>9} {:>3.0}%  … {} more",
                size as f64 / self.total * 100.0,
                hidden.len()
            );
        }
    }
}

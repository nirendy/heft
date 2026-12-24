use crate::safety::{SafetyVerdict, evaluate_path_safety};
use crate::tree::{DiskTree, NodeId, NodeKind};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanableFinding {
    pub node_id: NodeId,
    pub path: String,
    pub category: String,
    pub description: String,
    pub bytes: u64,
    pub safety: SafetyVerdict,
}

pub fn detect_cleanables(tree: &DiskTree, home: Option<&str>) -> Vec<CleanableFinding> {
    let mut findings = Vec::new();
    let mut stack = vec![tree.root];

    while let Some(id) = stack.pop() {
        let node = tree.get(id);
        let path = tree.full_path(id);

        if id != tree.root
            && let Some((cat, desc)) =
                classify_cleanable_node(&path, &node.name, node.kind, home.unwrap_or_default())
        {
            if node.allocated_size > 0 {
                findings.push(CleanableFinding {
                    node_id: id,
                    safety: evaluate_path_safety(&path, home),
                    path,
                    category: cat.to_string(),
                    description: desc.to_string(),
                    bytes: node.allocated_size,
                });
            }
            if matches!(node.kind, NodeKind::Dir) {
                continue;
            }
        }

        for child in tree.children(id) {
            stack.push(child);
        }
    }

    findings.sort_by_key(|b| std::cmp::Reverse(b.bytes));
    findings
}

fn inside_installed_software(path: &str, home: &str) -> bool {
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    let within_home = folder.strip_prefix(home).unwrap_or(folder);
    within_home.contains("/.")
        || within_home.contains("/Library/")
        || within_home.contains(".app/")
        || within_home.ends_with("/lib")
}

fn classify_cleanable_node(
    path: &str,
    name: &str,
    kind: NodeKind,
    home: &str,
) -> Option<(&'static str, &'static str)> {
    if matches!(kind, NodeKind::Dir) {
        match name {
            "node_modules" | ".venv" | "venv" | "__pycache__" | ".next" | ".nuxt"
                if inside_installed_software(path, home) => {}
            "target"
                if path.contains("/repos/")
                    || path.contains("/Projects/")
                    || path.contains("/src/") =>
            {
                return Some(("Rust Build Cache", "Cargo target build artifacts"));
            }
            "node_modules" => return Some(("Node Dependencies", "npm/pnpm/yarn node_modules")),
            ".next" | ".nuxt" | ".svelte-kit" | ".turbo" => {
                return Some(("Frontend Build Cache", "Framework build output cache"));
            }
            "DerivedData" if path.contains("Xcode") => {
                return Some(("Xcode DerivedData", "Xcode build intermediates & indexes"));
            }
            "__pycache__" | ".pytest_cache" | ".mypy_cache" | ".ruff_cache" => {
                return Some(("Python Cache", "Bytecode & test runner cache"));
            }
            ".venv" | "venv" => {
                return Some(("Python Virtualenv", "Recreateable virtual environment"));
            }
            ".gradle" => return Some(("Gradle Cache", "JVM/Android build cache")),
            _ => {}
        }
        if path.contains("/Library/Caches/") || path.contains("/.cache/") {
            let depth_after = path
                .split("/Library/Caches/")
                .nth(1)
                .or_else(|| path.split("/.cache/").nth(1))
                .unwrap_or("");
            if !depth_after.is_empty() && !depth_after.contains('/') {
                return Some(("App & System Caches", "Regenerable application cache"));
            }
        }
        if path.ends_with("/.cargo/registry") || path.ends_with("/.cargo/git") {
            return Some(("Cargo Registry Cache", "Downloaded crates cache"));
        }
        if path.ends_with("/.pnpm-store") || path.ends_with("/.npm") {
            return Some(("JS Package Cache", "Package manager tarball store"));
        }
        if path.ends_with("/Library/Logs") {
            return Some(("System & App Logs", "Diagnostic and application logs"));
        }
    } else if matches!(kind, NodeKind::File) {
        let lower = name.to_lowercase();
        if lower.ends_with(".dmg") || lower.ends_with(".pkg") || lower.ends_with(".iso") {
            return Some((
                "Disk Images & Installers",
                "Installer package or disk image",
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependencies_of_installed_tools_are_not_cleanup_candidates() {
        let candidate = |path: &str| {
            let name = path.rsplit('/').next().unwrap();
            classify_cleanable_node(path, name, NodeKind::Dir, "/Users/example").is_some()
        };
        for path in [
            "/Users/example/.bun/install/global/node_modules",
            "/Users/example/.nvm/versions/node/v24/lib/node_modules",
            "/Users/example/Library/pnpm/global/5/node_modules",
            "/Users/example/.tool/runtime/venv",
            "/Applications/Example.app/Contents/Resources/node_modules",
            "/opt/homebrew/lib/node_modules",
        ] {
            assert!(!candidate(path), "{path}");
        }
        for path in [
            "/Users/example/repos/app/node_modules",
            "/Users/example/repos/app/.venv",
            "/Users/example/work/app/packages/ui/node_modules",
        ] {
            assert!(candidate(path), "{path}");
        }
    }

    #[test]
    fn test_detect_cleanables() {
        let mut tree = DiskTree::new("/Users/example/repos");
        let app = tree.add_child(
            0,
            "myapp".into(),
            NodeKind::Dir,
            crate::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        let target = tree.add_child(
            app,
            "target".into(),
            NodeKind::Dir,
            crate::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        tree.add_child(
            target,
            "debug.bin".into(),
            NodeKind::File,
            crate::tree::EntryStats {
                logical_size: 1024,
                allocated_size: 50_000,
                file_count: 1,
                mtime: 0,
            },
        );
        let nm = tree.add_child(
            app,
            "node_modules".into(),
            NodeKind::Dir,
            crate::tree::EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 0,
            },
        );
        tree.add_child(
            nm,
            "pkg".into(),
            NodeKind::File,
            crate::tree::EntryStats {
                logical_size: 512,
                allocated_size: 20_000,
                file_count: 1,
                mtime: 0,
            },
        );
        tree.finalize_sizes();

        let findings = detect_cleanables(&tree, Some("/Users/example"));
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].category, "Rust Build Cache");
        assert_eq!(findings[0].bytes, 50_000);
    }
}

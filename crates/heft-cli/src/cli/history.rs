use super::CliResource;
use super::lens::RouteArgs;
use super::render::TreeArgs;
use anyhow::{Context, Result, ensure};
use clap::Args;
use heft_core::{
    HostId, Resource,
    snapshot::{CaptureData, HostSnapshot, SnapshotMeta, SnapshotScope},
    tree::VirtualTree,
};
use heft_lenses::LensRoute;
use heft_scanner::{LocalTelemetryCollector, SnapshotStore};
use std::path::{Path, PathBuf};

#[derive(Args, Debug)]
pub(super) struct Show {
    #[cfg(feature = "agent-review")]
    #[arg(long, help = "Attach Tool rules to a memory review in HEFT_FOLLOW_LOG")]
    propose_tools: Option<PathBuf>,
    #[arg(
        help = "Snapshot ID, latest local capture, or live (not for disk)",
        default_value = "latest"
    )]
    id: String,
    #[arg(
        long,
        value_enum,
        help = "What to show [default: the view's resource, or disk]"
    )]
    resource: Option<CliResource>,
    #[arg(
        long,
        help = "Exact saved disk root; required if latest could refer to several roots"
    )]
    root: Option<PathBuf>,
    #[command(flatten)]
    route: RouteArgs,
    #[command(flatten)]
    view: TreeArgs,
}

pub(super) fn age(created_at_ms: i64) -> String {
    let hours = (chrono::Utc::now().timestamp_millis() - created_at_ms).max(0) / 3_600_000;
    match hours {
        0 => "under 1h old".into(),
        1..48 => format!("{hours}h old"),
        _ => format!("{}d old", hours / 24),
    }
}

pub(super) fn sample() -> Result<heft_core::resources::TelemetrySnapshot> {
    let mut telemetry = LocalTelemetryCollector::new()?.collect(&HostId::LOCAL, "Local Machine")?;
    telemetry.processes.retain(|p| p.pid != std::process::id());
    Ok(telemetry)
}

pub(super) fn select(
    store: &SnapshotStore,
    id: &str,
    resource: Resource,
    host: &HostId,
    root: Option<&Path>,
) -> Result<HostSnapshot> {
    ensure!(
        root.is_none() || resource == Resource::Disk,
        "--root only applies to disk"
    );
    let saved = if id == "latest" {
        let mut newest: Vec<SnapshotMeta> = Vec::new();
        for meta in store.list(Some(host))? {
            let wanted =
                meta.includes(resource) && root.is_none_or(|p| p == Path::new(&meta.root_path));
            if wanted && !newest.iter().any(|m| m.root_path == meta.root_path) {
                newest.push(meta);
            }
        }
        if resource == Resource::Disk && newest.len() > 1 {
            let choices: Vec<String> = newest
                .iter()
                .map(|m| format!("--root {} ({})", m.root_path, age(m.created_at_ms)))
                .collect();
            anyhow::bail!(
                "several folders were captured; choose {}",
                choices.join(" or ")
            );
        }
        let newest = newest
            .first()
            .context("no matching snapshot; capture one with `heft snapshot save PATH`")?;
        store.load(&newest.id)?
    } else if id == "live" {
        ensure!(
            resource != Resource::Disk,
            "Use snapshot save ROOT for a fresh disk capture, then compare saved IDs"
        );
        ensure!(
            host == &HostId::LOCAL,
            "Live telemetry requires a local baseline"
        );
        let telemetry = sample()?;
        HostSnapshot::capture(
            host.clone(),
            telemetry.host.hostname.clone(),
            "Live",
            CaptureData {
                disk: None,
                telemetry: Some(telemetry),
                telemetry_history: vec![],
            },
            SnapshotScope::telemetry_only(),
            0,
        )
    } else {
        store.load(id)?
    };
    ensure!(
        &saved.meta.host_id == host,
        "Snapshot belongs to a different host"
    );
    ensure!(
        saved.meta.includes(resource),
        "Snapshot lacks {}",
        resource.label()
    );
    if resource == Resource::Disk {
        let disk = saved.disk.as_ref().context("Missing disk data")?;
        ensure!(
            disk.root_path == saved.meta.root_path
                && root.is_none_or(|p| p == Path::new(&disk.root_path)),
            "Disk roots differ"
        );
    } else {
        ensure!(saved.telemetry.is_some(), "Missing process data");
    }
    Ok(saved)
}

impl Show {
    pub(super) fn run(self, store: &SnapshotStore, json: bool) -> Result<()> {
        let lens = self
            .route
            .resolve(self.resource.map(Into::into), Resource::Disk)?;
        let (engine, route, resource) = (&lens.engine, &lens.route, lens.resource);
        let live = self.id == "live";
        let saved = select(
            store,
            &self.id,
            resource,
            &HostId::LOCAL,
            self.root.as_deref(),
        )?;
        let lenses = route.arrange.len();
        let levels = self.view.path_levels(lenses, json);
        let tree = match resource {
            Resource::Disk => {
                let disk = saved.disk.as_ref().context("No disk data")?;
                if route == &LensRoute::default() {
                    VirtualTree::from_disk_tree(disk, disk.root, levels)
                } else {
                    engine.project_disk(disk, route, levels)
                }
            }
            Resource::Cpu | Resource::Memory | Resource::Network => {
                let processes = &saved.telemetry.as_ref().context("No telemetry")?.processes;
                engine.project_processes(processes, route, resource)
            }
        };
        #[cfg(feature = "agent-review")]
        crate::investigation::Record {
            saved: &saved,
            resource,
            route,
            engine,
            view: lens.describe(),
            note: std::env::var("HEFT_FOLLOW_NOTE").unwrap_or_default(),
            proposal: self.propose_tools.as_deref(),
        }
        .append(&tree)?;
        if json {
            out!(
                "{}",
                serde_json::json!({"resource":resource,"snapshot":saved.meta,"route":route,"tree":tree})
            );
            return Ok(());
        }
        let root = &tree.nodes[tree.root];
        lens.require_match(root.size)?;
        let by = match lens.describe() {
            text if text.is_empty() => text,
            text => format!(" · by {text}"),
        };
        let source = if live {
            "live".into()
        } else {
            format!("{} ({})", saved.meta.id, age(saved.meta.created_at_ms))
        };
        if resource == Resource::Disk {
            out!(
                "disk {source} · {} · {} · {} files{by}",
                saved.meta.root_path,
                heft_core::format::format_bytes(root.size),
                root.item_count
            );
        } else {
            let total = match resource {
                Resource::Cpu => format!("{} of one core", tree.unit.format(root.size)),
                _ => tree.unit.format(root.size),
            };
            out!(
                "{} {source} · {total} · {} processes{by}",
                resource.as_str(),
                root.item_count
            );
        }
        self.view.print(&tree, lenses);
        Ok(())
    }
}

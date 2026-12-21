use super::{CliChangeResource, print_virtual_subtree};
use anyhow::{Context, Result, ensure};
use clap::Args;
use heft_core::{
    HostId,
    snapshot::{CaptureData, ChangeResource, HostSnapshot, SnapshotMeta, SnapshotScope},
    tree::VirtualTree,
};
use heft_lenses::{LensEngine, LensRoute, ProcessMetric, ResourceKind, default_lens_config_path};
use heft_scanner::{LocalTelemetryCollector, SnapshotStore};
use std::path::{Path, PathBuf};

#[derive(Args, Debug)]
pub(super) struct Show {
    #[arg(
        help = "Snapshot ID, latest local capture, or live (CPU and memory only)",
        default_value = "latest"
    )]
    id: String,
    #[arg(long, value_enum, default_value = "disk")]
    resource: CliChangeResource,
    #[arg(
        long,
        help = "Exact saved disk root; required if latest could refer to several roots"
    )]
    root: Option<PathBuf>,
    #[arg(long, help = "Ordered Lens dimensions, e.g. Project,Tool")]
    lens_route: Option<String>,
    #[arg(
        long,
        value_name = "DIMENSION=MARK",
        help = "Repeat to narrow the view. Leave MARK empty to inspect unmarked items"
    )]
    focus: Vec<String>,
    #[arg(long, default_value_t = 10)]
    top: usize,
    #[arg(long)]
    json: bool,
}

pub(super) fn includes(meta: &SnapshotMeta, resource: ChangeResource) -> bool {
    match resource {
        ChangeResource::Disk => meta.includes_disk(),
        ChangeResource::Cpu => meta.includes_cpu(),
        ChangeResource::Memory => meta.includes_memory(),
    }
}

pub(super) fn route(
    resource: ChangeResource,
    arrange: Option<&str>,
    focus: &[String],
) -> Result<(LensEngine, LensRoute)> {
    let engine = super::super::operator::rules(&default_lens_config_path())?;
    let kind = match resource {
        ChangeResource::Disk => ResourceKind::Disk,
        ChangeResource::Cpu => ResourceKind::Cpu,
        ChangeResource::Memory => ResourceKind::Memory,
    };
    let mut route = LensRoute::default();
    if let Some(order) = arrange {
        for name in order.split(',').map(str::trim) {
            ensure!(
                !route.arrange.iter().any(|n| n == name),
                "Repeated dimension: {name}"
            );
            route.arrange.push(name.to_owned());
        }
    }
    for filter in focus {
        let (name, value) = filter
            .split_once('=')
            .context("Expected --focus DIMENSION=MARK")?;
        ensure!(
            route
                .filters
                .insert(
                    name.to_owned(),
                    (!value.is_empty()).then(|| value.to_owned())
                )
                .is_none(),
            "Repeated focus: {name}"
        );
    }
    for name in route.arrange.iter().chain(route.filters.keys()) {
        ensure!(
            engine
                .config()
                .dimensions
                .iter()
                .any(|d| &d.dimension == name
                    && (d.policy.resources.is_empty() || d.policy.resources.contains(&kind))),
            "{name} is unavailable for {}; see lenses",
            kind.as_str()
        );
    }
    Ok((engine, route))
}

pub(super) fn sample() -> Result<heft_core::resources::TelemetrySnapshot> {
    let mut telemetry = LocalTelemetryCollector::new()?.collect(&HostId::LOCAL, "Local Machine")?;
    telemetry.processes.retain(|p| p.pid != std::process::id());
    Ok(telemetry)
}

pub(super) fn select(
    store: &SnapshotStore,
    id: &str,
    resource: ChangeResource,
    host: &HostId,
    root: Option<&Path>,
) -> Result<HostSnapshot> {
    ensure!(
        root.is_none() || resource == ChangeResource::Disk,
        "--root only applies to disk"
    );
    let saved = if id == "latest" {
        let mut candidates = store
            .list(Some(host))?
            .into_iter()
            .filter(|m| includes(m, resource) && root.is_none_or(|p| p == Path::new(&m.root_path)));
        let newest = candidates
            .next()
            .context("No matching snapshot; use snapshot save for a new capture")?;
        ensure!(
            resource != ChangeResource::Disk
                || !candidates.any(|m| m.root_path != newest.root_path),
            "Multiple saved roots; specify --root or a snapshot ID"
        );
        store.load(&newest.id)?
    } else if id == "live" {
        ensure!(
            resource != ChangeResource::Disk,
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
        includes(&saved.meta, resource),
        "Snapshot lacks {}",
        resource.label()
    );
    if resource == ChangeResource::Disk {
        let disk = saved.disk.as_ref().context("Missing disk data")?;
        ensure!(
            disk.root_path == saved.meta.root_path,
            if tree.is_byte_unit {
                heft_core::format::format_bytes(tree.nodes[tree.root].size)
            } else {
                format!("{:.1}%", tree.nodes[tree.root].size as f64 / 100.)
            } && root.is_none_or(|p| p == Path::new(&disk.root_path)),
            "Disk roots differ"
        );
    } else {
        ensure!(saved.telemetry.is_some(), "Missing process data");
    }
    Ok(saved)
}

impl Show {
    pub(super) fn run(self, store: &SnapshotStore) -> Result<()> {
        let resource = self.resource.into();
        let (engine, route) = route(resource, self.lens_route.as_deref(), &self.focus)?;
        let saved = select(
            store,
            &self.id,
            resource,
            &HostId::LOCAL,
            self.root.as_deref(),
        )?;
        let tree = match resource {
            ChangeResource::Disk => {
                let disk = saved.disk.as_ref().context("No disk data")?;
                if route == LensRoute::default() {
                    VirtualTree::from_disk_tree(disk, disk.root, 4)
                } else {
                    engine.project_disk(disk, &route, 4)
                }
            }
            ChangeResource::Cpu | ChangeResource::Memory => {
                let processes = &saved.telemetry.as_ref().context("No telemetry")?.processes;
                let metric = if resource == ChangeResource::Cpu {
                    ProcessMetric::Cpu
                } else {
                    ProcessMetric::Memory
                };
                engine.project_processes(processes, &route, metric)
            }
        };
        if self.json {
            println!(
                "{}",
                serde_json::json!({"resource":resource,"snapshot":saved.meta,"route":route,"tree":tree})
            );
        } else {
            println!(
                "{} · {} · {} · {} · {}",
                resource.label(),
                saved.meta.id,
                saved.meta.label,
                saved.meta.root_path,
                if tree.is_byte_unit {
                    heft_core::format::format_bytes(tree.nodes[tree.root].size)
                } else {
                    format!("{:.1}%", tree.nodes[tree.root].size as f64 / 100.)
                }
            );
            print_virtual_subtree(&tree, tree.root, 0, 4 + route.arrange.len(), self.top);
        }
        Ok(())
    }
}

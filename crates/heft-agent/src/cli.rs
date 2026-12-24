mod history;
use super::{expand_remote_tilde, run_stdio};
use anyhow::Result;
use clap::{Args, Parser, Subcommand, ValueEnum};
use heft_core::HostId;
use heft_core::format::{format_bytes, format_bytes_signed, format_pct};
use heft_core::snapshot::{
    ChangeMetric, ChangeResource, HostSnapshot, SnapshotScope, diff_snapshots,
};
use heft_core::tree::{VirtualNodeId, VirtualTree};
use heft_lenses::{LensEngine, LensRoute, ProcessMetric, default_lens_config_path};
use heft_scanner::{
    LocalTelemetryCollector, ScanOptions, ScanProgress, SnapshotStore, find_duplicates, scan_disk,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

pub(super) fn run_clap_from(args: &[String]) -> Result<()> {
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(e) if !e.use_stderr() => return Ok(e.print()?),
        Err(e) => return Err(e.into()),
    };
    if cli.stdio {
        return run_stdio(cli.idle_timeout_secs);
    }
    let json = cli.json;
    let hub = cli.hub.as_deref().map(heft_remote::HubClient::new);
    let default_hub = || heft_remote::HubClient::new("http://127.0.0.1:3086");
    let print = |value: serde_json::Value| -> Result<()> {
        if json {
            println!("{value}");
        } else {
            println!("{}", serde_json::to_string_pretty(&value)?);
        }
        Ok(())
    };
    match cli.command {
        Some(Commands::Serve(args)) => args.run(),
        Some(Commands::History { host, hours }) => {
            let since = chrono::Utc::now()
                .timestamp_millis()
                .saturating_sub(i64::try_from(hours.saturating_mul(3_600_000))?);
            print(hub.unwrap_or_else(default_hub).get(
                "/v1/history",
                Some(&host),
                &[("since_ms", &since.to_string())],
            )?)
        }
        Some(Commands::Drift { host, days }) => print(hub.unwrap_or_else(default_hub).get(
            "/v1/drift",
            host.as_deref(),
            &[("days", &days.to_string())],
        )?),
        Some(Commands::Scan {
            path,
            depth,
            top,
            lens_route,
        }) => cmd_scan(&path, depth, top, lens_route.as_deref(), json),
        Some(Commands::Status { host, live, detail }) => {
            if let Some(hub) = hub {
                print(hub.get(
                    "/v1/status",
                    host.as_deref(),
                    &[("live", &live.to_string()), ("detail", &detail)],
                )?)
            } else {
                anyhow::ensure!(
                    host.as_deref().is_none_or(|id| id == "local"),
                    "remote status requires --hub"
                );
                cmd_status(json, &detail)
            }
        }
        Some(Commands::Dupes { path, min_size }) => cmd_dupes(&path, min_size, json),
        Some(Commands::Review(args)) => args.run(),
        Some(Commands::Tag(args)) => match hub {
            Some(hub) => print(args.send(&hub)?),
            None => args.run(),
        },
        Some(Commands::Lenses { host }) => match hub {
            Some(hub) => print(hub.get("/v1/lenses", host.as_deref(), &[])?),
            None => {
                anyhow::ensure!(host.is_none(), "--host requires --hub");
                cmd_lenses(json)
            }
        },
        Some(Commands::Snapshot { store_dir, action }) => {
            if let (Some(hub), SnapshotAction::List { resource, host }) = (&hub, &action) {
                anyhow::ensure!(store_dir.is_none(), "--store-dir is local only");
                let mut items: Vec<heft_core::snapshot::SnapshotMeta> =
                    hub.get("/v1/snapshots", host.as_deref(), &[])?;
                if let Some(r) = resource {
                    items.retain(|m| history::includes(m, (*r).into()));
                }
                return print(serde_json::to_value(items)?);
            }
            cmd_snapshot(store_dir.as_deref(), action, json)
        }
        Some(Commands::Changes {
            from,
            to,
            focus,
            resource,
            metric,
            lens_route,
            top,
            store_dir,
        }) => cmd_changes(
            &from,
            to.as_deref(),
            ChangeQuery {
                focus: &focus,
                resource: resource.map(Into::into),
                metric: metric.into(),
                lens_route: lens_route.as_deref(),
                top,
            },
            store_dir.as_deref(),
            json,
        ),
        None => anyhow::bail!("No headless command provided"),
    }
}

struct ChangeQuery<'a> {
    focus: &'a [String],
    resource: Option<ChangeResource>,
    metric: ChangeMetric,
    lens_route: Option<&'a str>,
    top: usize,
}
#[derive(Parser, Debug)]
#[command(
    name = "heft",
    version,
    about = "Heft headless remote agent and CLI resource explorer"
)]
struct Cli {
    #[arg(long, global = true, env = "HEFT_HUB_URL")]
    hub: Option<String>,
    #[arg(long, global = true)]
    json: bool,
    #[arg(
        long,
        help = "Run as a versioned JSON-lines stdio agent for SSH remote sessions"
    )]
    stdio: bool,

    /// Exit after this many idle seconds between requests (0 disables).
    #[arg(long, default_value_t = 180)]
    idle_timeout_secs: u64,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Poll configured hosts and serve the loopback JSON API.
    Serve(super::serve::Serve),
    /// Compare hub telemetry against earlier days.
    Drift {
        #[arg(long)]
        host: Option<String>,
        #[arg(long, default_value_t = 7)]
        days: u32,
    },
    /// Query recorded host telemetry from the hub.
    History {
        #[arg(long)]
        host: String,
        #[arg(long, default_value_t = 24)]
        hours: u64,
    },
    #[command(
        about = "Scan once for missing child marks and ranked cleanup candidates, or review a disk snapshot"
    )]
    Review(super::operator::Review),
    #[command(
        about = "Preview an exact disk rule and resulting marks; --apply saves the verified edit"
    )]
    Tag(super::operator::Tag),
    #[command(about = "Scan a directory and print top folders or lens-routed buckets")]
    Scan {
        path: PathBuf,
        #[arg(long, default_value_t = 3)]
        depth: usize,
        #[arg(long, default_value_t = 10)]
        top: usize,
        #[arg(
            long,
            help = "Optional comma-separated custom lens dimensions (e.g. Care,Material or Tool,Project)"
        )]
        lens_route: Option<String>,
    },
    #[command(about = "Show live CPU, Memory, Volume, and top process status")]
    Status {
        #[arg(long)]
        host: Option<String>,
        #[arg(long)]
        live: bool,
        #[arg(long,default_value="full",value_parser=["summary","full"])]
        detail: String,
    },
    #[command(about = "Find duplicate files using 3-stage xxHash3")]
    Dupes {
        path: PathBuf,
        #[arg(long, default_value_t = 64 * 1024)]
        min_size: u64,
    },
    #[command(about = "List configured multi-lens dimensions and saved views")]
    Lenses {
        #[arg(long)]
        host: Option<String>,
    },
    #[command(about = "Capture, list, or delete saved point-in-time host snapshots")]
    Snapshot {
        #[arg(long)]
        store_dir: Option<PathBuf>,
        #[command(subcommand)]
        action: SnapshotAction,
    },
    #[command(
        about = "Compare a baseline with a saved ID; defaults to latest saved disk or live CPU/RAM"
    )]
    Changes {
        from: String,
        to: Option<String>,
        #[arg(long, value_name = "DIMENSION=MARK")]
        focus: Vec<String>,
        #[arg(long, value_enum)]
        resource: Option<CliChangeResource>,
        #[arg(long, value_enum, default_value_t = CliChangeMetric::Growth)]
        metric: CliChangeMetric,
        #[arg(
            long,
            help = "Optional comma-separated custom lens dimensions (e.g. Care,Project or Tool,Project)"
        )]
        lens_route: Option<String>,
        #[arg(long, default_value_t = 15)]
        top: usize,
        #[arg(long)]
        store_dir: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
enum SnapshotAction {
    #[command(about = "Capture and save a compressed snapshot (Disk, CPU, and/or Memory)")]
    Save(SnapshotSaveArgs),
    #[command(about = "Explore a saved capture with current Lens rules, without a disk scan")]
    Show(history::Show),
    #[command(about = "List saved snapshots")]
    List {
        #[arg(long)]
        host: Option<String>,
        #[arg(long, value_enum)]
        resource: Option<CliChangeResource>,
    },
    #[command(about = "Delete a saved snapshot by ID")]
    Delete { id: String },
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum CliSnapshotScope {
    Full,
    Disk,
    Cpu,
    Memory,
    Telemetry,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum CliChangeResource {
    Disk,
    Cpu,
    Memory,
}

impl From<CliChangeResource> for ChangeResource {
    fn from(r: CliChangeResource) -> Self {
        match r {
            CliChangeResource::Disk => ChangeResource::Disk,
            CliChangeResource::Cpu => ChangeResource::Cpu,
            CliChangeResource::Memory => ChangeResource::Memory,
        }
    }
}

#[derive(Args, Debug)]
struct SnapshotSaveArgs {
    #[arg(
        help = "Disk-only capture by default; omit path for CPU + memory or choose --scope full"
    )]
    path: Option<PathBuf>,
    #[arg(long, value_enum)]
    scope: Option<CliSnapshotScope>,
    #[arg(long, default_value = "")]
    label: String,
    #[arg(long, default_value_t = 60_000)]
    max_nodes: usize,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum CliChangeMetric {
    Growth,
    Shrink,
    All,
}

impl From<CliChangeMetric> for ChangeMetric {
    fn from(m: CliChangeMetric) -> Self {
        match m {
            CliChangeMetric::Growth => ChangeMetric::Growth,
            CliChangeMetric::Shrink => ChangeMetric::Shrink,
            CliChangeMetric::All => ChangeMetric::AbsChange,
        }
    }
}

fn cmd_scan(
    path: &Path,
    depth: usize,
    top: usize,
    lens_route: Option<&str>,
    json: bool,
) -> Result<()> {
    let start = Instant::now();
    let progress = Arc::new(ScanProgress::default());
    let tree = scan_disk(path, &ScanOptions::default(), progress)?;

    let vtree = if let Some(route_str) = lens_route {
        let home = dirs::home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".into());
        let engine = LensEngine::load_or_default(&default_lens_config_path(), &home)?;
        let arrange: Vec<String> = route_str
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let route = LensRoute {
            arrange,
            filters: BTreeMap::new(),
        };
        engine.project_disk(&tree, &route, depth)
    } else {
        VirtualTree::from_disk_tree(&tree, tree.root, depth)
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&vtree)?);
        return Ok(());
    }

    println!(
        "{}  {} · {} files · {:.2}s",
        tree.root_path,
        format_bytes(tree.total_bytes()),
        tree.total_files(),
        start.elapsed().as_secs_f64()
    );
    print_virtual_subtree(&vtree, vtree.root, 0, depth, top);
    Ok(())
}

fn print_virtual_subtree(
    vtree: &VirtualTree,
    vid: VirtualNodeId,
    indent: usize,
    max_depth: usize,
    top: usize,
) {
    if indent >= max_depth {
        return;
    }
    let root_size = vtree.nodes[vtree.root].size.max(1);
    let children = vtree.children_of(vid);
    for (idx, &cid) in children.iter().take(top).enumerate() {
        let node = &vtree.nodes[cid];
        let pct = (node.size as f64 / root_size as f64) * 100.0;
        let prefix = "  ".repeat(indent + 1);
        let branch = if idx + 1 == children.len().min(top) {
            "└─"
        } else {
            "├─"
        };
        let size_str = if vtree.is_byte_unit {
            format_bytes(node.size)
        } else {
            format!("{:.1}%", node.size as f64 / 100.0)
        };
        println!(
            "{prefix}{:>9}  {:>4.1}%  {branch} {}",
            size_str, pct, node.label
        );
        print_virtual_subtree(vtree, cid, indent + 1, max_depth, top);
    }
    if children.len() > top {
        let prefix = "  ".repeat(indent + 1);
        println!("{prefix}   … {} more", children.len() - top);
    }
}

fn cmd_status(json: bool, detail: &str) -> Result<()> {
    let mut collector = LocalTelemetryCollector::new()?;
    let snap = collector.collect_with_detail(
        &HostId::LOCAL,
        "Local Machine",
        if detail == "summary" {
            heft_core::resources::TelemetryDetail::Summary
        } else {
            heft_core::resources::TelemetryDetail::Full
        },
    )?;
    if json {
        println!("{}", serde_json::to_string_pretty(&snap)?);
        return Ok(());
    }
    println!(
        "Host: {} ({} / {})",
        snap.host.hostname, snap.host.os, snap.host.arch
    );
    println!(
        "CPU:  {} ({} cores) · {} · load {:.2} {:.2} {:.2}",
        snap.host.cpu_brand,
        snap.host.core_count,
        format_pct(snap.cpu.total_pct),
        snap.cpu.load_avg[0],
        snap.cpu.load_avg[1],
        snap.cpu.load_avg[2]
    );
    println!(
        "RAM:  {} / {} ({})",
        format_bytes(snap.memory.used_bytes),
        format_bytes(snap.memory.total_bytes),
        format_pct(snap.memory.used_pct())
    );
    println!("\nVolumes:");
    for v in &snap.volumes {
        println!(
            "  {:<20} {:>9} free / {:>9} total ({:.1}% used)",
            v.mount_point,
            format_bytes(v.available_bytes),
            format_bytes(v.total_bytes),
            v.used_pct()
        );
    }
    println!("\nTop Processes:");
    for p in snap.processes.iter().take(10) {
        println!(
            "  {:>6}  {:>5.1}% CPU  {:>9}  {}",
            p.pid,
            p.cpu_pct,
            format_bytes(p.effective_memory_bytes()),
            p.name
        );
    }
    Ok(())
}

fn cmd_dupes(path: &Path, min_size: u64, json: bool) -> Result<()> {
    let report = find_duplicates(path, min_size)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    println!(
        "Scanned {} files, hashed {}, {} duplicate groups ({} reclaimable)",
        report.files_scanned,
        report.files_hashed,
        report.groups.len(),
        format_bytes(report.total_wasted_bytes)
    );
    for g in report.groups.iter().take(20) {
        println!(
            "\n  {} each · {} wasted ({} copies)",
            format_bytes(g.file_size),
            format_bytes(g.wasted_bytes),
            g.paths.len()
        );
        for p in &g.paths {
            println!("    {p}");
        }
    }
    Ok(())
}

fn cmd_lenses(json: bool) -> Result<()> {
    let home = dirs::home_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".into());
    let engine = LensEngine::load_or_default(&default_lens_config_path(), &home)?;
    let cfg = engine.config();
    if json {
        println!("{}", serde_json::to_string(cfg)?);
        return Ok(());
    }
    println!("Dimensions ({}):", cfg.dimensions.len());
    for d in &cfg.dimensions {
        let scopes: Vec<&str> = d.policy.resources.iter().map(|r| r.as_str()).collect();
        println!(
            "  - {} [{}] — {}",
            d.dimension,
            scopes.join(", "),
            d.policy.question
        );
    }
    println!("\nSaved Views ({}):", cfg.views.len());
    for v in &cfg.views {
        println!(
            "  - {} ({}) : {}",
            v.name,
            v.resource.as_str(),
            v.route.arrange.join(" -> ")
        );
    }
    Ok(())
}

pub(super) fn open_store(store_dir: Option<&Path>) -> Result<SnapshotStore> {
    match store_dir {
        Some(dir) => SnapshotStore::at(dir),
        None => SnapshotStore::open_default(),
    }
}

fn cmd_snapshot(store_dir: Option<&Path>, action: SnapshotAction, json: bool) -> Result<()> {
    let store = open_store(store_dir)?;
    match action {
        SnapshotAction::Save(args) => {
            let scope = match args.scope {
                Some(CliSnapshotScope::Full) => SnapshotScope::all(),
                Some(CliSnapshotScope::Disk) => SnapshotScope::disk_only(),
                Some(CliSnapshotScope::Cpu) => SnapshotScope::from_parts(false, true, false),
                Some(CliSnapshotScope::Memory) => SnapshotScope::from_parts(false, false, true),
                Some(CliSnapshotScope::Telemetry) => SnapshotScope::telemetry_only(),
                None => {
                    if args.path.is_some() {
                        SnapshotScope::disk_only()
                    } else {
                        SnapshotScope::telemetry_only()
                    }
                }
            };
            anyhow::ensure!(
                scope.has_disk || args.path.is_none(),
                "A telemetry-only capture does not take a disk path"
            );
            let tree = if scope.has_disk {
                let p = args
                    .path
                    .as_ref()
                    .map(|p| expand_remote_tilde(&p.to_string_lossy()))
                    .unwrap_or_else(|| expand_remote_tilde("~"));
                let progress = Arc::new(ScanProgress::default());
                Some(scan_disk(
                    &p.canonicalize()?,
                    &ScanOptions::default(),
                    progress,
                )?)
            } else {
                None
            };
            let (host_name, tel) = if scope.has_cpu || scope.has_memory {
                let sample = history::sample()?;
                (sample.host.hostname.clone(), Some(sample))
            } else {
                let name = dirs::home_dir()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "local".to_string());
                (name, None)
            };
            let snap = HostSnapshot::capture(
                HostId::LOCAL,
                &host_name,
                args.label,
                heft_core::snapshot::CaptureData {
                    disk: tree.as_ref(),
                    telemetry: tel,
                    telemetry_history: Vec::new(),
                },
                scope,
                args.max_nodes,
            );
            let meta = store.save(&snap)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&meta)?);
            } else {
                let badges = meta.scope_badges().join("+");
                let summary = if meta.includes_disk() {
                    format!(
                        "{} · {} files",
                        format_bytes(meta.total_bytes),
                        meta.total_files
                    )
                } else {
                    format!(
                        "CPU {} · RAM {}",
                        meta.cpu_pct.map_or("—".into(), |c| format!("{c:.1}%")),
                        meta.mem_used_bytes.map_or("—".into(), format_bytes)
                    )
                };
                println!(
                    "Saved [{badges}] snapshot {}  ({})  {summary}",
                    meta.id, meta.label
                );
            }
        }
        SnapshotAction::Show(args) => args.run(&store, json)?,
        SnapshotAction::List { host, resource } => {
            anyhow::ensure!(host.is_none(), "--host requires --hub");
            let mut items = store.list(None)?;
            if let Some(r) = resource {
                items.retain(|m| history::includes(m, r.into()));
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&items)?);
                return Ok(());
            }
            if items.is_empty() {
                println!("No saved snapshots in {}", store.dir().display());
                return Ok(());
            }
            println!("Snapshots in {} ({}):", store.dir().display(), items.len());
            for m in items {
                let pin = if m.pinned { "*" } else { " " };
                let scope_str = m.scope_badges().join(",");
                let metric = if m.includes_disk() {
                    format!("{} ({} files)", format_bytes(m.total_bytes), m.total_files)
                } else {
                    format!(
                        "CPU {} / RAM {}",
                        m.cpu_pct.map_or("—".into(), |v| format!("{v:.1}%")),
                        m.mem_used_bytes.map_or("—".into(), format_bytes)
                    )
                };
                println!(
                    " {pin} {:<30}  [{:<12}]  {:<24}  {}  ({})",
                    m.id, scope_str, metric, m.root_path, m.label
                );
            }
        }
        SnapshotAction::Delete { id } => {
            store.delete(&id)?;
            if json {
                println!("{}", serde_json::json!({"deleted":id}));
            } else {
                println!("Deleted snapshot {id}");
            }
        }
    }
    Ok(())
}

fn cmd_changes(
    from_id: &str,
    to_id: Option<&str>,
    input: ChangeQuery<'_>,
    store_dir: Option<&Path>,
    json: bool,
) -> Result<()> {
    let ChangeQuery {
        focus,
        resource,
        metric,
        lens_route,
        top,
    } = input;
    let store = open_store(store_dir)?;
    let meta = store.load_meta(from_id)?;
    let chosen_resource = resource.unwrap_or_else(|| {
        if meta.includes_disk() {
            ChangeResource::Disk
        } else if meta.includes_memory() {
            ChangeResource::Memory
        } else {
            ChangeResource::Cpu
        }
    });
    let disk = chosen_resource == ChangeResource::Disk;
    let mut before = history::select(&store, from_id, chosen_resource, &meta.host_id, None)?;
    let target = to_id.unwrap_or(if disk { "latest" } else { "live" });
    let mut after = history::select(
        &store,
        target,
        chosen_resource,
        &meta.host_id,
        disk.then(|| Path::new(&meta.root_path)),
    )?;
    if target == "latest" {
        anyhow::ensure!(
            after.meta.created_at_ms > before.meta.created_at_ms,
            "No newer matching capture; choose two IDs or save a new capture"
        );
    }
    for snap in [&mut before, &mut after] {
        if disk {
            snap.telemetry = None;
        } else {
            snap.disk = None;
        }
    }
    let diff = diff_snapshots(&before, &after);
    let routed = if lens_route.is_some() || !focus.is_empty() {
        anyhow::ensure!(
            meta.host_id == HostId::LOCAL,
            "Run Lens comparisons on the snapshot host"
        );
        let (engine, route) = history::route(chosen_resource, lens_route, focus)?;
        Some(match chosen_resource {
            ChangeResource::Disk => engine.project_diff(&diff, &route, metric, 4),
            ChangeResource::Cpu => {
                engine.project_process_diff(&diff, &route, ProcessMetric::Cpu, metric)
            }
            ChangeResource::Memory => {
                engine.project_process_diff(&diff, &route, ProcessMetric::Memory, metric)
            }
        })
    } else {
        None
    };
    if json {
        if let Some(tree) = routed {
            println!(
                "{}",
                serde_json::json!({"resource":chosen_resource,"before_id":diff.before_id,"after_id":diff.after_id,"before_at_ms":diff.before_at_ms,"after_at_ms":diff.after_at_ms,"tree":tree})
            );
        } else {
            println!("{}", serde_json::to_string_pretty(&diff)?);
        }
        return Ok(());
    }

    println!(
        "Changes [{}]: {} ({}) -> {} ({})",
        chosen_resource.label(),
        diff.before_label,
        diff.before_id,
        diff.after_label,
        diff.after_id
    );
    if !focus.is_empty() {
        println!(
            "Focus: {} (totals below are for the full capture)",
            focus.join(", ")
        );
    }
    match chosen_resource {
        ChangeResource::Disk => {
            println!(
                "Root: {}   Net: {}   Growth: +{}   Shrink: -{}",
                diff.root_path,
                format_bytes_signed(diff.net_bytes),
                format_bytes(diff.growth_bytes),
                format_bytes(diff.shrink_bytes)
            );
        }
        ChangeResource::Cpu => {
            println!(
                "CPU: {:.1}% -> {:.1}% ({:+.1}%)",
                diff.before_cpu_pct.unwrap_or(0.0),
                diff.after_cpu_pct.unwrap_or(0.0),
                diff.after_cpu_pct.unwrap_or(0.0) - diff.before_cpu_pct.unwrap_or(0.0)
            );
        }
        ChangeResource::Memory => {
            let b = diff.before_mem_bytes.unwrap_or(0);
            let a = diff.after_mem_bytes.unwrap_or(0);
            println!(
                "Memory: {} -> {} ({})",
                format_bytes(b),
                format_bytes(a),
                format_bytes_signed(a as i64 - b as i64)
            );
        }
    }

    if let Some(vtree) = routed {
        print_virtual_subtree(&vtree, vtree.root, 0, 4, top);
        return Ok(());
    }

    let vtree = match chosen_resource {
        ChangeResource::Disk => VirtualTree::from_diff(&diff, metric, 4),
        ChangeResource::Cpu | ChangeResource::Memory => {
            VirtualTree::from_process_diff(&diff, chosen_resource, metric)
        }
    };
    print_virtual_subtree(&vtree, vtree.root, 0, 4, top);
    Ok(())
}

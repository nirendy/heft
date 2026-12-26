mod explain;
mod history;
mod lens;
mod note;
mod render;
use super::{expand_remote_tilde, run_stdio};
use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
pub(super) use explain::{Reached, describe_reach};
use heft_core::format::{format_bytes, format_bytes_signed, format_pct};
use heft_core::resources::NetworkSnapshot;
use heft_core::snapshot::{
    ChangeMetric, HostSnapshot, SnapshotMeta, SnapshotScope, diff_snapshots,
};
use heft_core::tree::VirtualTree;
use heft_core::{HostId, Resource};
use heft_lenses::{default_lens_config_path, load_or_create_config};
use heft_scanner::{
    LocalTelemetryCollector, ScanOptions, ScanProgress, SnapshotStore, find_duplicates, scan_disk,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

const DEFAULT_HUB: &str = "http://127.0.0.1:3086";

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
    let default_hub = || heft_remote::HubClient::new(DEFAULT_HUB);
    let hub_hint = || {
        format!(
            "no hub answered at {}; start one with `heft serve` or pass --hub URL",
            cli.hub.as_deref().unwrap_or(DEFAULT_HUB)
        )
    };
    let print = |value: serde_json::Value| super::output::emit(&value, json);
    match cli.command {
        Some(Commands::Serve(args)) => args.run(),
        Some(Commands::History { host, hours }) => {
            let since = chrono::Utc::now()
                .timestamp_millis()
                .saturating_sub(i64::try_from(hours.saturating_mul(3_600_000))?);
            print(
                hub.unwrap_or_else(default_hub)
                    .get(
                        "/v1/history",
                        Some(&host),
                        &[("since_ms", &since.to_string())],
                    )
                    .with_context(hub_hint)?,
            )
        }
        Some(Commands::Drift { host, days }) => print(
            hub.unwrap_or_else(default_hub)
                .get("/v1/drift", host.as_deref(), &[("days", &days.to_string())])
                .with_context(hub_hint)?,
        ),
        Some(Commands::Scan { path, route, view }) => cmd_scan(&path, &route, &view, json),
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
        Some(Commands::Review(args)) => args.run(json),
        Some(Commands::Tag(args)) => match hub {
            Some(hub) => print(args.send(&hub)?),
            None => args.run(json),
        },
        Some(Commands::Note(args)) => args.run(hub.as_ref(), json),
        Some(Commands::Explain(args)) => match hub {
            Some(hub) => args.ask(&hub, json),
            None => args.run(json),
        },
        Some(Commands::Lenses {
            from_parent: Some(change),
            off,
            apply,
            config,
            ..
        }) => {
            anyhow::ensure!(hub.is_none(), "--from-parent is local only");
            explain::from_parent(&change, !off, apply, config, json)
        }
        Some(Commands::Lenses { host, .. }) => match hub {
            Some(hub) => print(hub.get("/v1/lenses", host.as_deref(), &[])?),
            None => {
                anyhow::ensure!(host.is_none(), "--host requires --hub");
                cmd_lenses(json)
            }
        },
        Some(Commands::Snapshot { store_dir, action }) => {
            if let (Some(hub), SnapshotAction::List { resource, host }) = (&hub, &action) {
                anyhow::ensure!(store_dir.is_none(), "--store-dir is local only");
                let mut items: Vec<SnapshotMeta> =
                    hub.get("/v1/snapshots", host.as_deref(), &[])?;
                if let Some(r) = resource {
                    items.retain(|m| m.includes((*r).into()));
                }
                return print(serde_json::to_value(items)?);
            }
            cmd_snapshot(store_dir.as_deref(), action, json)
        }
        Some(Commands::Changes {
            from,
            to,
            resource,
            metric,
            route,
            view,
            store_dir,
        }) => cmd_changes(
            &from,
            to.as_deref(),
            ChangeQuery {
                resource: resource.map(Into::into),
                metric: metric.into(),
                route: &route,
                view: &view,
            },
            store_dir.as_deref(),
            json,
        ),
        None => home(),
    }
}

struct ChangeQuery<'a> {
    resource: Option<Resource>,
    metric: ChangeMetric,
    route: &'a lens::RouteArgs,
    view: &'a render::TreeArgs,
}

#[derive(Parser, Debug)]
#[command(
    name = "heft",
    version,
    about = "Explore disk, CPU, memory and network by lens; run without a command for an overview"
)]
struct Cli {
    #[arg(
        long,
        global = true,
        env = "HEFT_HUB_URL",
        value_name = "URL",
        help = "Query a running hub instead of this machine"
    )]
    hub: Option<String>,
    #[arg(long, global = true, help = "Print JSON instead of text or TOON")]
    json: bool,
    #[arg(
        long,
        help = "Run as a versioned JSON-lines stdio agent for SSH remote sessions"
    )]
    stdio: bool,

    #[arg(
        long,
        default_value_t = 180,
        help = "Exit after this many idle seconds between --stdio requests; 0 disables"
    )]
    idle_timeout_secs: u64,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    #[command(about = "Poll configured hosts and serve the loopback JSON API")]
    Serve(super::serve::Serve),
    #[command(about = "Compare hub telemetry against earlier days; needs a running hub")]
    Drift {
        #[arg(long)]
        host: Option<String>,
        #[arg(long, default_value_t = 7)]
        days: u32,
    },
    #[command(about = "Query recorded host telemetry; needs a running hub")]
    History {
        #[arg(long)]
        host: String,
        #[arg(long, default_value_t = 24)]
        hours: u64,
    },
    #[command(about = "Rank cleanup candidates and unmarked folders from a scan or saved snapshot")]
    Review(super::operator::Review),
    #[command(about = "Preview marking one path and what it inherits; --apply saves the rule")]
    Tag(super::operator::Tag),
    #[command(about = "Read, write and move the notes that explain a decision about a path")]
    Note(note::Note),
    #[command(about = "Scan a directory now, largest first, optionally grouped by lens")]
    Scan {
        path: PathBuf,
        #[command(flatten)]
        route: lens::RouteArgs,
        #[command(flatten)]
        view: render::TreeArgs,
    },
    #[command(about = "Show live CPU, memory, network, volumes and top processes")]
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
    #[command(
        about = "Say which rule gave a path or process its marks, which rules lost and why, and what a correction would also change"
    )]
    Explain(explain::Explain),
    #[command(about = "List lens dimensions, their marks and saved views")]
    Lenses {
        #[arg(long)]
        host: Option<String>,
        #[arg(
            long,
            value_name = "DIM",
            conflicts_with = "host",
            help = "Preview giving processes with no DIM mark the mark of the process that started them; --apply saves it"
        )]
        from_parent: Option<String>,
        #[arg(long, requires = "from_parent", help = "Turn --from-parent off again")]
        off: bool,
        #[arg(long, requires = "from_parent")]
        apply: bool,
        #[arg(long, requires = "from_parent")]
        config: Option<PathBuf>,
    },
    #[command(about = "Capture, list, or delete saved point-in-time host snapshots")]
    Snapshot {
        #[arg(long)]
        store_dir: Option<PathBuf>,
        #[command(subcommand)]
        action: SnapshotAction,
    },
    #[command(
        about = "Show what changed since a snapshot: against a second ID, or the latest disk capture, or live processes"
    )]
    Changes {
        from: String,
        to: Option<String>,
        #[arg(long, value_enum)]
        resource: Option<CliResource>,
        #[arg(long, value_enum, default_value_t = CliChangeMetric::Growth)]
        metric: CliChangeMetric,
        #[command(flatten)]
        route: lens::RouteArgs,
        #[command(flatten)]
        view: render::TreeArgs,
        #[arg(long)]
        store_dir: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
enum SnapshotAction {
    #[command(about = "Capture and save a compressed snapshot (disk, CPU, memory, network)")]
    Save(SnapshotSaveArgs),
    #[command(about = "Explore a saved capture with current Lens rules, without a disk scan")]
    Show(history::Show),
    #[command(about = "List saved snapshots")]
    List {
        #[arg(long)]
        host: Option<String>,
        #[arg(long, value_enum)]
        resource: Option<CliResource>,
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
    Network,
    Telemetry,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
enum CliResource {
    Disk,
    Cpu,
    Memory,
    Network,
}

impl From<CliResource> for Resource {
    fn from(r: CliResource) -> Self {
        match r {
            CliResource::Disk => Self::Disk,
            CliResource::Cpu => Self::Cpu,
            CliResource::Memory => Self::Memory,
            CliResource::Network => Self::Network,
        }
    }
}

#[derive(Args, Debug)]
struct SnapshotSaveArgs {
    #[arg(
        help = "Disk-only capture by default; omit path for CPU, memory and network, or choose --scope full"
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
    route: &lens::RouteArgs,
    view: &render::TreeArgs,
    json: bool,
) -> Result<()> {
    let lens = (!route.is_empty())
        .then(|| route.resolve(Some(Resource::Disk), Resource::Disk))
        .transpose()?;
    let start = Instant::now();
    let progress = Arc::new(ScanProgress::default());
    let tree = scan_disk(path, &ScanOptions::default(), progress)
        .with_context(|| format!("cannot scan {}", path.display()))?;
    let lenses = lens.as_ref().map_or(0, |l| l.route.arrange.len());
    let levels = view.path_levels(lenses, json);
    let vtree = match &lens {
        Some(lens) => lens.engine.project_disk(&tree, &lens.route, levels),
        None => VirtualTree::from_disk_tree(&tree, tree.root, levels),
    };
    if json {
        out!("{}", serde_json::to_string(&vtree)?);
        return Ok(());
    }
    let shown = vtree.nodes[vtree.root].size;
    if let Some(lens) = &lens {
        lens.require_match(shown)?;
    }
    out!(
        "disk {} · {} · {} files · {:.1}s{}",
        tree.root_path,
        format_bytes(shown),
        vtree.nodes[vtree.root].item_count,
        start.elapsed().as_secs_f64(),
        lens.map_or(String::new(), |l| format!(" · by {}", l.describe()))
    );
    view.print(&vtree, lenses);
    Ok(())
}

pub(super) fn home() -> Result<()> {
    let store = SnapshotStore::open_default()?;
    let telemetry = LocalTelemetryCollector::new()?.collect_with_detail(
        &HostId::LOCAL,
        "Local Machine",
        heft_core::resources::TelemetryDetail::Summary,
    )?;
    let config = super::operator::rules(&default_lens_config_path())?.into_config();
    let snapshots = store.list(None)?;
    out!(
        "heft {} · explore disk, CPU, memory and network by lens",
        env!("CARGO_PKG_VERSION")
    );
    out!(
        "{} · CPU {} · RAM {} of {}",
        telemetry.host.hostname,
        format_pct(telemetry.cpu.total_pct),
        format_bytes(telemetry.memory.used_bytes),
        format_bytes(telemetry.memory.total_bytes)
    );
    if let Some(volume) = telemetry
        .volumes
        .iter()
        .find(|v| v.mount_point == "/System/Volumes/Data")
        .or_else(|| telemetry.volumes.iter().find(|v| v.mount_point == "/"))
    {
        out!(
            "disk {} free of {}",
            format_bytes(volume.available_bytes),
            format_bytes(volume.total_bytes)
        );
    }
    let latest_disk = snapshots.iter().find(|m| m.includes(Resource::Disk));
    match latest_disk {
        Some(m) => out!(
            "snapshots {} · latest disk {} · {} · {}",
            snapshots.len(),
            m.id,
            m.root_path,
            history::age(m.created_at_ms)
        ),
        None => out!("snapshots {} · no disk capture yet", snapshots.len()),
    }
    let names: Vec<&str> = config
        .dimensions
        .iter()
        .map(|d| d.dimension.as_str())
        .collect();
    out!("lenses {}", names.join(", "));
    out!("next:");
    match latest_disk {
        Some(m) => out!("  heft snapshot show {} --lens-route Care,Material", m.id),
        None => out!("  heft snapshot save ~"),
    }
    out!("  heft snapshot show live --resource memory --lens-route Tool");
    out!("  heft scan <PATH> --lens-route Tool,Project");
    out!("  heft explain <PATH|PID>");
    out!("  heft lenses");
    Ok(())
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
        out!("{}", serde_json::to_string_pretty(&snap)?);
        return Ok(());
    }
    out!(
        "Host: {} ({} / {})",
        snap.host.hostname,
        snap.host.os,
        snap.host.arch
    );
    out!(
        "CPU:  {} ({} cores) · {} · load {:.2} {:.2} {:.2}",
        snap.host.cpu_brand,
        snap.host.core_count,
        format_pct(snap.cpu.total_pct),
        snap.cpu.load_avg[0],
        snap.cpu.load_avg[1],
        snap.cpu.load_avg[2]
    );
    out!(
        "RAM:  {} / {} ({})",
        format_bytes(snap.memory.used_bytes),
        format_bytes(snap.memory.total_bytes),
        format_pct(snap.memory.used_pct())
    );
    if let Some(network) = &snap.network {
        let unit = Resource::Network.unit();
        out!(
            "Net:  {} down · {} up",
            unit.format(network.received_per_sec),
            unit.format(network.sent_per_sec)
        );
    }
    out!("\nVolumes:");
    for v in &snap.volumes {
        out!(
            "  {:<20} {:>9} free / {:>9} total ({:.1}% used)",
            v.mount_point,
            format_bytes(v.available_bytes),
            format_bytes(v.total_bytes),
            v.used_pct()
        );
    }
    if snap.processes.is_empty() {
        return Ok(());
    }
    out!("\nTop Processes:");
    for p in snap.processes.iter().take(10) {
        out!(
            "  {:>6}  {:>5.1}% CPU  {:>9}  {:>11}  {}",
            p.pid,
            p.cpu_pct,
            format_bytes(p.effective_memory_bytes()),
            p.network.map_or("-".into(), |net| Resource::Network
                .unit()
                .format(net.per_sec())),
            p.name
        );
    }
    Ok(())
}

fn cmd_dupes(path: &Path, min_size: u64, json: bool) -> Result<()> {
    let report = find_duplicates(path, min_size)?;
    if json {
        out!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    out!(
        "Scanned {} files, hashed {}, {} duplicate groups ({} reclaimable)",
        report.files_scanned,
        report.files_hashed,
        report.groups.len(),
        format_bytes(report.total_wasted_bytes)
    );
    for g in report.groups.iter().take(20) {
        out!(
            "\n  {} each · {} wasted ({} copies)",
            format_bytes(g.file_size),
            format_bytes(g.wasted_bytes),
            g.paths.len()
        );
        for p in &g.paths {
            out!("    {p}");
        }
    }
    Ok(())
}

fn cmd_lenses(json: bool) -> Result<()> {
    let home = dirs::home_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".into());
    let path = default_lens_config_path();
    let cfg = load_or_create_config(&path, &home)?;
    if json {
        out!("{}", serde_json::to_string(&cfg)?);
        return Ok(());
    }
    out!("rules {}", path.display());
    out!("dimensions:");
    for d in &cfg.dimensions {
        let scopes: Vec<&str> = d.policy.resources.iter().map(|r| r.as_str()).collect();
        out!(
            "  {} [{}] {}",
            d.dimension,
            scopes.join(","),
            d.policy.question
        );
        let marks: Vec<&str> = d.known_marks().into_iter().collect();
        let source = match &d.derive {
            Some(rule) => format!(" (from {}; tag that instead)", rule.from),
            None if !d.each.is_empty() => " + one per folder or app".to_string(),
            None => String::new(),
        };
        out!("    {}{source}", render::shortlist(&marks));
        if d.policy.from_parent {
            out!("    processes without a mark take it from the process that started them");
        }
    }
    out!("views (--view NAME):");
    for v in &cfg.views {
        let filters: Vec<String> = v
            .route
            .filters
            .iter()
            .map(|(dim, mark)| format!(" where {dim}={}", mark.as_deref().unwrap_or("")))
            .collect();
        out!(
            "  {} [{}] {}{}",
            v.name,
            v.resource.as_str(),
            v.route.arrange.join(" > "),
            filters.concat()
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

fn process_summary(meta: &SnapshotMeta) -> String {
    let held = Resource::OF_PROCESSES
        .into_iter()
        .filter(|&r| meta.includes(r));
    let amount = |of: Resource| format!("{} {}", of.label(), of.unit().format(meta.amount(of)));
    held.map(amount).collect::<Vec<_>>().join(" · ")
}

fn cmd_snapshot(store_dir: Option<&Path>, action: SnapshotAction, json: bool) -> Result<()> {
    let store = open_store(store_dir)?;
    match action {
        SnapshotAction::Save(args) => {
            let scope = match args.scope {
                Some(CliSnapshotScope::Full) => SnapshotScope::all(),
                Some(CliSnapshotScope::Disk) => SnapshotScope::only(Resource::Disk),
                Some(CliSnapshotScope::Cpu) => SnapshotScope::only(Resource::Cpu),
                Some(CliSnapshotScope::Memory) => SnapshotScope::only(Resource::Memory),
                Some(CliSnapshotScope::Network) => SnapshotScope::only(Resource::Network),
                Some(CliSnapshotScope::Telemetry) => SnapshotScope::telemetry_only(),
                None => {
                    if args.path.is_some() {
                        SnapshotScope::only(Resource::Disk)
                    } else {
                        SnapshotScope::telemetry_only()
                    }
                }
            };
            anyhow::ensure!(
                scope.includes(Resource::Disk) || args.path.is_none(),
                "A telemetry-only capture does not take a disk path"
            );
            let tree = if scope.includes(Resource::Disk) {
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
            let (host_name, tel) = if scope.includes_processes() {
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
                out!("{}", serde_json::to_string_pretty(&meta)?);
            } else {
                let badges = meta.scope_badges().join("+");
                let summary = if meta.includes(Resource::Disk) {
                    format!(
                        "{} · {} files",
                        format_bytes(meta.total_bytes),
                        meta.total_files
                    )
                } else {
                    process_summary(&meta)
                };
                out!(
                    "Saved [{badges}] snapshot {}  ({})  {summary}",
                    meta.id,
                    meta.label
                );
            }
        }
        SnapshotAction::Show(args) => args.run(&store, json)?,
        SnapshotAction::List { host, resource } => {
            anyhow::ensure!(host.is_none(), "--host requires --hub");
            let mut items = store.list(None)?;
            if let Some(r) = resource {
                items.retain(|m| m.includes(r.into()));
            }
            if json {
                out!("{}", serde_json::to_string_pretty(&items)?);
                return Ok(());
            }
            if items.is_empty() {
                out!("No saved snapshots in {}", store.dir().display());
                return Ok(());
            }
            out!("Snapshots in {} ({}):", store.dir().display(), items.len());
            for m in items {
                let pin = if m.pinned { "*" } else { " " };
                let scope_str = m.scope_badges().join(",");
                let metric = if m.includes(Resource::Disk) {
                    format!("{} ({} files)", format_bytes(m.total_bytes), m.total_files)
                } else {
                    process_summary(&m)
                };
                out!(
                    " {pin} {:<30}  [{:<12}]  {:<24}  {}  ({})",
                    m.id,
                    scope_str,
                    metric,
                    m.root_path,
                    m.label
                );
            }
        }
        SnapshotAction::Delete { id } => {
            store.delete(&id)?;
            if json {
                out!("{}", serde_json::json!({"deleted":id}));
            } else {
                out!("Deleted snapshot {id}");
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
        resource,
        metric,
        route,
        view,
    } = input;
    let store = open_store(store_dir)?;
    let meta = store.load_meta(from_id)?;
    let captured = meta.main_resource();
    let lens = (!route.is_empty())
        .then(|| route.resolve(resource, captured))
        .transpose()?;
    let chosen_resource = lens
        .as_ref()
        .map_or(resource.unwrap_or(captured), |l| l.resource);
    let lenses = lens.as_ref().map_or(0, |l| l.route.arrange.len());
    let levels = view.path_levels(lenses, json);
    let disk = chosen_resource == Resource::Disk;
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
    let routed = if let Some(lens) = &lens {
        anyhow::ensure!(
            meta.host_id == HostId::LOCAL,
            "Run Lens comparisons on the snapshot host"
        );
        let (engine, route) = (&lens.engine, &lens.route);
        Some(match chosen_resource {
            Resource::Disk => engine.project_diff(&diff, route, metric, levels),
            Resource::Cpu | Resource::Memory | Resource::Network => {
                engine.project_process_diff(&diff, route, chosen_resource, metric)
            }
        })
    } else {
        None
    };
    if json {
        if let Some(tree) = routed {
            out!(
                "{}",
                serde_json::json!({"resource":chosen_resource,"before_id":diff.before_id,"after_id":diff.after_id,"before_at_ms":diff.before_at_ms,"after_at_ms":diff.after_at_ms,"tree":tree})
            );
        } else {
            out!("{}", serde_json::to_string_pretty(&diff)?);
        }
        return Ok(());
    }

    out!(
        "Changes [{}]: {} ({}) -> {} ({})",
        chosen_resource.label(),
        diff.before_label,
        diff.before_id,
        diff.after_label,
        diff.after_id
    );
    if let Some(lens) = &lens {
        out!(
            "By {} (totals below are for the full capture)",
            lens.describe()
        );
    }
    match chosen_resource {
        Resource::Disk => {
            out!(
                "Root: {}   Net: {}   Growth: +{}   Shrink: -{}",
                diff.root_path,
                format_bytes_signed(diff.net_bytes),
                format_bytes(diff.growth_bytes),
                format_bytes(diff.shrink_bytes)
            );
        }
        Resource::Cpu => {
            out!(
                "CPU: {:.1}% -> {:.1}% ({:+.1}%)",
                diff.before_cpu_pct.unwrap_or(0.0),
                diff.after_cpu_pct.unwrap_or(0.0),
                diff.after_cpu_pct.unwrap_or(0.0) - diff.before_cpu_pct.unwrap_or(0.0)
            );
        }
        Resource::Memory => {
            let b = diff.before_mem_bytes.unwrap_or(0);
            let a = diff.after_mem_bytes.unwrap_or(0);
            out!(
                "Memory: {} -> {} ({})",
                format_bytes(b),
                format_bytes(a),
                format_bytes_signed(a as i64 - b as i64)
            );
        }
        Resource::Network => {
            let rate = |network: Option<NetworkSnapshot>| network.unwrap_or_default().per_sec();
            let (before, after) = (rate(diff.before_network), rate(diff.after_network));
            let unit = Resource::Network.unit();
            out!(
                "Network: {} -> {} ({})",
                unit.format(before),
                unit.format(after),
                unit.format_change(after as i64 - before as i64)
            );
        }
    }

    let vtree = routed.unwrap_or_else(|| match chosen_resource {
        Resource::Disk => VirtualTree::from_diff(&diff, metric, levels),
        Resource::Cpu | Resource::Memory | Resource::Network => {
            VirtualTree::from_process_diff(&diff, chosen_resource, metric)
        }
    });
    if vtree.children_of(vtree.root).is_empty() {
        out!("no {} matches", metric.label());
    }
    view.print(&vtree, lenses);
    Ok(())
}

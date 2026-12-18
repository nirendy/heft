pub struct ChangeQuery<'a> {
    pub resource: Option<ChangeResource>,
    pub metric: ChangeMetric,
    pub lens_route: Option<&'a str>,
    pub top: usize,
}
use anyhow::Result;
use clap::{Args, Parser, Subcommand, ValueEnum};
use heft_core::format::{format_bytes, format_bytes_signed, format_pct};
use heft_core::protocol::{AgentEvent, AgentRequest, PROTOCOL_VERSION};
use heft_core::snapshot::{
    ChangeMetric, ChangeResource, HostSnapshot, SnapshotScope, diff_snapshots,
};
use heft_core::tree::{VirtualNodeId, VirtualTree};
use heft_lenses::{LensEngine, LensRoute, ProcessMetric, default_lens_config_path};
use heft_scanner::actions::{delete_paths, signal_process};
use heft_scanner::disk::{ScanOptions, ScanProgress, scan_disk};
use heft_scanner::dupes::find_duplicates;
use heft_scanner::resources::LocalTelemetryCollector;
use heft_scanner::snapshots::SnapshotStore;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

#[derive(Parser, Debug)]
#[command(
    name = "heft",
    version,
    about = "Heft headless remote agent and CLI resource explorer"
)]
struct Cli {
    #[arg(
        long,
        help = "Run as a versioned JSON-lines stdio agent for SSH remote sessions"
    )]
    stdio: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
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
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Show live CPU, Memory, Volume, and top process status")]
    Status {
        #[arg(long)]
        json: bool,
    },
    #[command(about = "Find duplicate files using 3-stage xxHash3")]
    Dupes {
        path: PathBuf,
        #[arg(long, default_value_t = 64 * 1024)]
        min_size: u64,
        #[arg(long)]
        json: bool,
    },
    #[command(about = "List configured multi-lens dimensions and saved views")]
    Lenses,
    #[command(about = "Capture, list, or delete saved point-in-time host snapshots")]
    Snapshot {
        #[arg(long)]
        store_dir: Option<PathBuf>,
        #[command(subcommand)]
        action: SnapshotAction,
    },
    #[command(about = "Compare two saved snapshots (or a baseline snapshot vs live state)")]
    Changes {
        from: String,
        #[arg(default_value = "live")]
        to: String,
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
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
enum SnapshotAction {
    #[command(about = "Capture and save a compressed snapshot (Disk, CPU, and/or Memory)")]
    Save(SnapshotSaveArgs),
    #[command(about = "List saved snapshots")]
    List {
        #[arg(long)]
        json: bool,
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
    #[arg(help = "Path to scan when capturing disk state (omit for CPU/Memory-only snapshot)")]
    path: Option<PathBuf>,
    #[arg(long, value_enum)]
    scope: Option<CliSnapshotScope>,
    #[arg(long, default_value = "")]
    label: String,
    #[arg(long, default_value_t = 60_000)]
    max_nodes: usize,
    #[arg(long)]
    json: bool,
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

pub fn run_cli_main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(res) = try_run_cli_from_args(&args) {
        return res;
    }
    eprintln!(
        "Usage: heft-agent [--agent] (--stdio | version | status | scan <path> | dupes <path> | lenses | snapshot ... | changes <from> [to])"
    );
    std::process::exit(2);
}

pub fn try_run_cli_from_args(args: &[String]) -> Option<Result<()>> {
    if args.len() <= 1 {
        return None;
    }

    if args[1] == "--agent" {
        let rest = &args[2..];
        return Some(match rest.first().map(String::as_str) {
            Some("version") | Some("--version") | Some("-V") => {
                println!("heft-agent {}", env!("CARGO_PKG_VERSION"));
                Ok(())
            }
            Some("--stdio") | Some("stdio") => run_stdio(),
            Some(_) => {
                let mut forwarded = vec![args[0].clone()];
                forwarded.extend(rest.iter().cloned());
                run_clap_from(&forwarded)
            }
            None => Err(anyhow::anyhow!(
                "Missing --agent subcommand (expected --stdio or version)"
            )),
        });
    }

    match args[1].as_str() {
        "--stdio" | "status" | "scan" | "dupes" | "lenses" | "snapshot" | "changes" | "--help"
        | "-h" | "--version" | "-V" => Some(run_clap_from(args)),
        _ => None,
    }
}

fn run_clap_from(args: &[String]) -> Result<()> {
    let cli = Cli::try_parse_from(args)?;
    if cli.stdio {
        return run_stdio();
    }
    match cli.command {
        Some(Commands::Scan {
            path,
            depth,
            top,
            lens_route,
            json,
        }) => cmd_scan(&path, depth, top, lens_route.as_deref(), json),
        Some(Commands::Status { json }) => cmd_status(json),
        Some(Commands::Dupes {
            path,
            min_size,
            json,
        }) => cmd_dupes(&path, min_size, json),
        Some(Commands::Lenses) => cmd_lenses(),
        Some(Commands::Snapshot { store_dir, action }) => {
            cmd_snapshot(store_dir.as_deref(), action)
        }
        Some(Commands::Changes {
            from,
            to,
            resource,
            metric,
            lens_route,
            top,
            store_dir,
            json,
        }) => cmd_changes(
            &from,
            &to,
            ChangeQuery {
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

pub fn run_stdio() -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let mut telemetry = LocalTelemetryCollector::new()?;

    for line in BufReader::new(stdin.lock()).lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: AgentRequest = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(err) => {
                emit(
                    &mut out,
                    &AgentEvent::Error {
                        message: format!("Invalid request JSON: {err}"),
                    },
                )?;
                continue;
            }
        };

        match req {
            AgentRequest::Hello => {
                let snap = telemetry.collect("remote", "Remote")?;
                emit(
                    &mut out,
                    &AgentEvent::HelloAck {
                        version: PROTOCOL_VERSION,
                        host: snap.host,
                    },
                )?;
            }
            AgentRequest::Telemetry => {
                let snapshot = telemetry.collect("remote", "Remote")?;
                emit(&mut out, &AgentEvent::Telemetry { snapshot })?;
            }
            AgentRequest::ScanDisk {
                path,
                max_depth,
                include_hidden,
            } => {
                let start = Instant::now();
                let progress = Arc::new(ScanProgress::default());
                let prog_clone = progress.clone();
                let expanded = expand_remote_tilde(&path);
                let handle = std::thread::spawn(move || {
                    let opts = ScanOptions {
                        max_depth,
                        include_hidden,
                        ..ScanOptions::default()
                    };
                    scan_disk(&expanded, &opts, prog_clone)
                });

                while !handle.is_finished() {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    if handle.is_finished() {
                        break;
                    }
                    let current_path = progress.current_path.read().clone();
                    emit(
                        &mut out,
                        &AgentEvent::ScanProgress {
                            files: progress.files.load(Ordering::Relaxed),
                            bytes: progress.bytes.load(Ordering::Relaxed),
                            current_path,
                        },
                    )?;
                }

                match handle
                    .join()
                    .map_err(|_| anyhow::anyhow!("Scanner panicked"))?
                {
                    Ok(tree) => {
                        let compact = tree.compact(80_000);
                        emit(
                            &mut out,
                            &AgentEvent::ScanComplete {
                                tree: compact,
                                elapsed_ms: start.elapsed().as_millis() as u64,
                            },
                        )?;
                    }
                    Err(err) => {
                        emit(
                            &mut out,
                            &AgentEvent::Error {
                                message: err.to_string(),
                            },
                        )?;
                    }
                }
            }
            AgentRequest::FindDupes { path, min_size } => {
                let expanded = expand_remote_tilde(&path);
                match find_duplicates(&expanded, min_size) {
                    Ok(report) => emit(&mut out, &AgentEvent::DupeComplete { report })?,
                    Err(err) => emit(
                        &mut out,
                        &AgentEvent::Error {
                            message: err.to_string(),
                        },
                    )?,
                }
            }
            AgentRequest::DeletePaths { paths, permanent } => {
                let outcome = delete_paths(&paths, permanent);
                emit(
                    &mut out,
                    &AgentEvent::ActionResult {
                        ok: outcome.ok,
                        message: outcome.message,
                        freed_bytes: outcome.freed_bytes,
                    },
                )?;
            }
            AgentRequest::SignalProcess { pid, force } => {
                let outcome = signal_process(pid, force);
                emit(
                    &mut out,
                    &AgentEvent::ActionResult {
                        ok: outcome.ok,
                        message: outcome.message,
                        freed_bytes: outcome.freed_bytes,
                    },
                )?;
            }
        }
    }

    Ok(())
}

fn expand_remote_tilde(raw: &str) -> PathBuf {
    if raw == "~"
        && let Some(h) = dirs::home_dir()
    {
        return h;
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(h) = dirs::home_dir()
    {
        return h.join(rest);
    }
    PathBuf::from(raw)
}

fn emit(out: &mut impl Write, event: &AgentEvent) -> Result<()> {
    let line = serde_json::to_string(event)?;
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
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

fn cmd_status(json: bool) -> Result<()> {
    let mut collector = LocalTelemetryCollector::new()?;
    let snap = collector.collect("local", "Local Machine")?;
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

fn cmd_lenses() -> Result<()> {
    let home = dirs::home_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".into());
    let engine = LensEngine::load_or_default(&default_lens_config_path(), &home)?;
    let cfg = engine.config();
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

fn open_store(store_dir: Option<&Path>) -> Result<SnapshotStore> {
    match store_dir {
        Some(dir) => SnapshotStore::at(dir),
        None => SnapshotStore::open_default(),
    }
}

fn cmd_snapshot(store_dir: Option<&Path>, action: SnapshotAction) -> Result<()> {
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
                        SnapshotScope::all()
                    } else {
                        SnapshotScope::telemetry_only()
                    }
                }
            };
            let tree = if scope.has_disk {
                let p = args
                    .path
                    .as_ref()
                    .map(|p| expand_remote_tilde(&p.to_string_lossy()))
                    .unwrap_or_else(|| expand_remote_tilde("~"));
                let progress = Arc::new(ScanProgress::default());
                Some(scan_disk(&p, &ScanOptions::default(), progress)?)
            } else {
                None
            };
            let (host_name, tel, hist) = if scope.has_cpu || scope.has_memory {
                let mut collector = LocalTelemetryCollector::new()?;
                let first = collector.collect("local", "Local Machine")?;
                let host_name = first.host.hostname.clone();
                std::thread::sleep(std::time::Duration::from_millis(120));
                let second = collector.collect("local", &host_name)?;
                (host_name, Some(second.clone()), vec![first, second])
            } else {
                let name = dirs::home_dir()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "local".to_string());
                (name, None, Vec::new())
            };
            let snap = HostSnapshot::capture(
                "local",
                &host_name,
                args.label,
                heft_core::snapshot::CaptureData {
                    disk: tree.as_ref(),
                    telemetry: tel,
                    telemetry_history: hist,
                },
                scope,
                args.max_nodes,
            );
            let meta = store.save(&snap)?;
            if args.json {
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
        SnapshotAction::List { json } => {
            let items = store.list(None)?;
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
                        "CPU {:.1}% / RAM {}",
                        m.cpu_pct.unwrap_or(0.0),
                        format_bytes(m.mem_used_bytes.unwrap_or(0))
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
            println!("Deleted snapshot {id}");
        }
    }
    Ok(())
}

fn cmd_changes(
    from_id: &str,
    to_id: &str,
    input: ChangeQuery<'_>,
    store_dir: Option<&Path>,
    json: bool,
) -> Result<()> {
    let ChangeQuery {
        resource,
        metric,
        lens_route,
        top,
    } = input;
    let store = open_store(store_dir)?;
    let before = store.load(from_id)?;
    let after = if to_id.eq_ignore_ascii_case("live") {
        anyhow::ensure!(
            before.meta.host_id == "local",
            "A live CLI comparison requires a local baseline"
        );
        let want_disk = before.disk.is_some()
            && !matches!(resource, Some(ChangeResource::Cpu | ChangeResource::Memory));
        let tree = if want_disk && let Some(ref b_disk) = before.disk {
            let progress = Arc::new(ScanProgress::default());
            Some(scan_disk(
                Path::new(&b_disk.root_path),
                &ScanOptions::default(),
                progress,
            )?)
        } else {
            None
        };
        let mut collector = LocalTelemetryCollector::new()?;
        let _ = collector.collect("local", "Local Machine")?;
        std::thread::sleep(std::time::Duration::from_millis(120));
        let tel = collector.collect("local", "Local Machine")?;
        let scope = SnapshotScope::from_parts(tree.is_some(), true, true);
        HostSnapshot::capture(
            "local",
            tel.host.hostname.clone(),
            "Live Current Scan",
            heft_core::snapshot::CaptureData {
                disk: tree.as_ref(),
                telemetry: Some(tel),
                telemetry_history: vec![],
            },
            scope,
            0,
        )
    } else {
        store.load(to_id)?
    };

    let diff = diff_snapshots(&before, &after);
    if json {
        println!("{}", serde_json::to_string_pretty(&diff)?);
        return Ok(());
    }

    let chosen_resource = resource.unwrap_or({
        if diff.has_disk_diff {
            ChangeResource::Disk
        } else if diff.has_memory_diff {
            ChangeResource::Memory
        } else {
            ChangeResource::Cpu
        }
    });

    println!(
        "Changes [{}]: {} ({}) -> {} ({})",
        chosen_resource.label(),
        diff.before_label,
        diff.before_id,
        diff.after_label,
        diff.after_id
    );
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

    if let Some(route_str) = lens_route {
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
        let vtree = match chosen_resource {
            ChangeResource::Disk => engine.project_diff(&diff, &route, metric, 4),
            ChangeResource::Cpu => {
                engine.project_process_diff(&diff, &route, ProcessMetric::Cpu, metric)
            }
            ChangeResource::Memory => {
                engine.project_process_diff(&diff, &route, ProcessMetric::Memory, metric)
            }
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cli_dispatch_recognizes_headless_and_gui_args() {
        let tmp = tempfile::tempdir().unwrap();
        let store_arg = tmp.path().to_string_lossy().into_owned();
        assert!(try_run_cli_from_args(&["heft".into()]).is_none());
        assert!(try_run_cli_from_args(&["heft".into(), "/Users/example/repos".into()]).is_none());
        assert!(
            try_run_cli_from_args(&["heft".into(), "--agent".into(), "version".into()]).is_some()
        );
        assert!(try_run_cli_from_args(&["heft".into(), "lenses".into()]).is_some());
        assert!(
            try_run_cli_from_args(&[
                "heft".into(),
                "snapshot".into(),
                "--store-dir".into(),
                store_arg,
                "list".into(),
            ])
            .unwrap()
            .is_ok()
        );
        assert!(
            try_run_cli_from_args(&["heft".into(), "changes".into(), "../bad".into()])
                .unwrap()
                .is_err()
        );
    }
}

use anyhow::{Result, anyhow};
use heft_core::{HostId, format::format_bytes};
use heft_lenses::{Coverage, FALLBACK_MARKS, LensEngine, UsageError, UsageReport, UsageScope};
use heft_scanner::LocalTelemetryCollector;
use serde_json::json;
use std::collections::BTreeSet;

pub(super) fn show(
    engine: &LensEngine,
    scope: UsageScope<'_>,
    dimensions: &[String],
    top: usize,
    json: bool,
) -> Result<()> {
    let mut snap = LocalTelemetryCollector::new()?.collect(&HostId::LOCAL, "Local Machine")?;
    snap.processes.retain(|p| p.pid != std::process::id());
    let report = engine
        .group_usage(scope, &snap.processes, dimensions)
        .map_err(|error| match error {
            UsageError::EmptyRoute => anyhow!("Choose at least one shared Lens dimension"),
            UsageError::Duplicate(name) => anyhow!("Duplicate dimension: {name}"),
            UsageError::Unsupported(name, resource) => {
                anyhow!("{name} is not a configured {} dimension", resource.as_str())
            }
        })?;
    let root = scope.disk().map(|tree| &tree.root_path);
    let host = &snap.host.hostname;
    let cpu = report
        .cpu_pct
        .as_ref()
        .and_then(|c| fraction(c.classified, c.total));
    let memory = report
        .memory_bytes
        .as_ref()
        .and_then(|c| fraction(c.classified as f64, c.total as f64));
    if json {
        println!(
            "{}",
            json!({
                "disk_root": root,
                "cpu_host": report.cpu_pct.as_ref().map(|_| host),
                "memory_host": report.memory_bytes.as_ref().map(|_| host),
                "timestamp_ms": snap.timestamp_ms,
                "dimensions": dimensions,
                "coverage": {
                    "classification_basis": "any_requested_mark",
                    "excluded_attribution_marks": FALLBACK_MARKS,
                    "processes": report.processes,
                    "cpu_pct": report.cpu_pct,
                    "memory_bytes": report.memory_bytes,
                    "cpu_classified_fraction": cpu,
                    "memory_classified_fraction": memory,
                    "cpu_tool_or_project_fraction": report.cpu_pct.as_ref().and_then(|c| fraction(c.attribution.as_ref()?.tool_or_project, c.total)),
                    "memory_tool_or_project_fraction": report.memory_bytes.as_ref().and_then(|c| fraction(c.attribution.as_ref()?.tool_or_project as f64, c.total as f64)),
                },
                "groups": report.groups,
            })
        );
        return Ok(());
    }
    if let Some(root) = root {
        println!("Disk: {root}");
    }
    println!("Host: {host} · classified by any requested mark · collector excluded");
    if let Some(c) = &report.cpu_pct {
        println!(
            "CPU (100% = one core): {:.2}% / {:.2}% · {}",
            c.classified,
            c.total,
            summary(c, cpu, report.processes)
        );
        print_attribution(c, |v| v);
    }
    if let Some(c) = &report.memory_bytes {
        println!(
            "Process memory (footprint or RSS): {} / {} · {}",
            format_bytes(c.classified),
            format_bytes(c.total),
            summary(c, memory, report.processes)
        );
        print_attribution(c, |v| v as f64);
    }
    print_groups(&report, dimensions, root.is_some(), top);
    Ok(())
}

fn fraction(classified: f64, total: f64) -> Option<f64> {
    (total > 0.0).then(|| classified / total)
}

fn summary<T>(coverage: &Coverage<T>, fraction: Option<f64>, processes: usize) -> String {
    let share = fraction.map_or_else(
        || "no observed usage".into(),
        |v| format!("{:.2}% classified", v * 100.0),
    );
    format!(
        "{share} · {}/{processes} processes · {}/{} with positive usage",
        coverage.classified_processes,
        coverage.classified_positive_processes,
        coverage.positive_processes
    )
}

fn print_attribution<T: Copy>(coverage: &Coverage<T>, number: impl Fn(T) -> f64) {
    let Some(a) = &coverage.attribution else {
        return;
    };
    let share = |v| {
        fraction(number(v), number(coverage.total))
            .map_or_else(|| "—".into(), |f| format!("{:.2}%", f * 100.0))
    };
    println!(
        "  Tool or Project (excluding fallback marks): {} · {} processes · {} with positive usage",
        share(a.tool_or_project),
        a.attributed_processes,
        a.attributed_positive_processes
    );
    println!(
        "  Tool {} · Project {} · Workspace {}",
        share(a.tool),
        share(a.project),
        share(a.workspace)
    );
    println!(
        "  Workspace only {} · fallback only {} · unclassified {}",
        share(a.workspace_only),
        share(a.fallback_only),
        share(a.unclassified)
    );
}

fn print_groups(report: &UsageReport, dimensions: &[String], disk: bool, top: usize) {
    let rows = &report.groups;
    let mut selected = BTreeSet::new();
    if disk {
        print!("{:>12} ", "Allocated");
        selected.extend(
            (0..rows.len())
                .filter(|&i| rows[i].disk_bytes > 0)
                .take(top),
        );
    }
    if report.cpu_pct.is_some() {
        print!("{:>9} ", "CPU");
        let mut indices: Vec<_> = (0..rows.len()).filter(|&i| rows[i].cpu_pct > 0.0).collect();
        indices.sort_by(|&a, &b| rows[b].cpu_pct.total_cmp(&rows[a].cpu_pct));
        selected.extend(indices.into_iter().take(top));
    }
    if report.memory_bytes.is_some() {
        print!("{:>12} ", "Memory");
        let mut indices: Vec<_> = (0..rows.len())
            .filter(|&i| rows[i].memory_bytes > 0)
            .collect();
        indices.sort_by_key(|&i| std::cmp::Reverse(rows[i].memory_bytes));
        selected.extend(indices.into_iter().take(top));
    }
    println!(" {}", dimensions.join(" → "));
    for i in selected {
        let row = &rows[i];
        if disk {
            print!("{:>12} ", format_bytes(row.disk_bytes));
        }
        if report.cpu_pct.is_some() {
            print!("{:>8.2}% ", row.cpu_pct);
        }
        if report.memory_bytes.is_some() {
            print!("{:>12} ", format_bytes(row.memory_bytes));
        }
        let label = row
            .marks
            .iter()
            .map(|v| v.as_deref().unwrap_or("(unmarked)"))
            .collect::<Vec<_>>()
            .join(" → ");
        println!(" {label}");
    }
}

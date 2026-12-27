use super::expand_remote_tilde;
use anyhow::Result;
use heft_core::{
    HostId,
    protocol::{AgentEvent, AgentRequest, PROTOCOL_VERSION},
    scan_preview::ScanPreview,
};
use heft_scanner::{
    LocalTelemetryCollector, ScanOptions, ScanProgress, execute, find_duplicates,
    scan_disk_streaming,
};
use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::sync::{Arc, atomic::Ordering};
use std::time::{Duration, Instant};

pub(super) fn run_stdio() -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let mut telemetry = None;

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
            AgentRequest::Hello | AgentRequest::Telemetry => {
                let collector = match telemetry.as_mut() {
                    Some(collector) => collector,
                    None => telemetry.insert(LocalTelemetryCollector::new()?),
                };
                let snapshot = collector.collect(&HostId::LOCAL, "Remote")?;
                let event = if matches!(req, AgentRequest::Hello) {
                    AgentEvent::HelloAck {
                        version: PROTOCOL_VERSION,
                        host: snapshot.host,
                    }
                } else {
                    AgentEvent::Telemetry { snapshot }
                };
                emit(&mut out, &event)?;
            }
            AgentRequest::ScanDisk {
                path,
                max_depth,
                include_hidden,
            } => {
                let options = ScanOptions {
                    max_depth,
                    include_hidden,
                    ..ScanOptions::default()
                };
                scan(&mut out, &path, options)?;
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
            AgentRequest::Execute { action } => {
                emit(
                    &mut out,
                    &AgentEvent::ActionResult {
                        outcome: execute(action),
                    },
                )?;
            }
        }
    }

    Ok(())
}

fn scan(out: &mut impl Write, path: &str, options: ScanOptions) -> Result<()> {
    let start = Instant::now();
    let progress = Arc::new(ScanProgress::default());
    let worker = progress.clone();
    let expanded = expand_remote_tilde(path);
    let previews = std::env::var_os(ScanPreview::ENV).is_some_and(|v| v == "1");
    let (sender, receiver) = sync_channel(1);
    let handle = std::thread::spawn(move || {
        scan_disk_streaming(&expanded, &options, worker, |tree| {
            if previews {
                let _ = sender.try_send(tree);
            }
        })
    });

    let mut last_preview = None;
    loop {
        let preview = match receiver.recv_timeout(Duration::from_millis(250)) {
            Ok(tree) => {
                if last_preview.is_some_and(|at: Instant| at.elapsed() < Duration::from_millis(500))
                {
                    continue;
                }
                last_preview = Some(Instant::now());
                Some(ScanPreview::from_tree(&tree))
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let event = AgentEvent::ScanProgress {
            files: progress.files.load(Ordering::Relaxed),
            bytes: progress.bytes.load(Ordering::Relaxed),
            current_path: progress.current_path.read().clone(),
            preview,
        };
        if let Err(err) = emit(out, &event) {
            progress.cancel.store(true, Ordering::Relaxed);
            return Err(err);
        }
    }
    let event = match handle
        .join()
        .map_err(|_| anyhow::anyhow!("Scanner panicked"))?
    {
        Ok(tree) => AgentEvent::ScanComplete {
            tree: tree.compact(80_000),
            elapsed_ms: start.elapsed().as_millis() as u64,
        },
        Err(err) => AgentEvent::Error {
            message: err.to_string(),
        },
    };
    emit(out, &event)
}

fn emit(out: &mut impl Write, event: &AgentEvent) -> Result<()> {
    serde_json::to_writer(&mut *out, event)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

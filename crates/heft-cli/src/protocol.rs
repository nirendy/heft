use super::expand_remote_tilde;
use anyhow::Result;
use heft_core::{
    HostId,
    protocol::{AgentEvent, AgentRequest, PROTOCOL_VERSION},
    resources::TelemetryDetail,
};
use heft_scanner::{
    LocalTelemetryCollector, ScanOptions, ScanProgress, execute, find_duplicates, list,
    scan_disk_streaming,
};
use std::io::{BufRead, Write};
use std::sync::{Arc, atomic::Ordering};
use std::time::Instant;

pub(super) fn run_stdio(idle_timeout_secs: u64) -> Result<()> {
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let mut telemetry = LocalTelemetryCollector::for_detail(TelemetryDetail::Summary)?;
    let mut follows_processes = false;

    for line in request_lines_with_idle_timeout(idle_timeout_secs) {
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
                let snap = telemetry.collect_with_detail(
                    &HostId::LOCAL,
                    "Remote",
                    TelemetryDetail::Summary,
                )?;
                emit(
                    &mut out,
                    &AgentEvent::HelloAck {
                        version: PROTOCOL_VERSION,
                        host: snap.host,
                    },
                )?;
            }
            AgentRequest::Telemetry { detail } => {
                if detail == TelemetryDetail::Full && !follows_processes {
                    telemetry = LocalTelemetryCollector::new()?;
                    follows_processes = true;
                }
                let snapshot = telemetry.collect_with_detail(&HostId::LOCAL, "Remote", detail)?;
                emit(
                    &mut out,
                    &AgentEvent::Telemetry {
                        snapshot: Box::new(snapshot),
                    },
                )?;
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
                let (send, previews) = std::sync::mpsc::sync_channel(1);
                let handle = std::thread::spawn(move || {
                    let opts = ScanOptions {
                        max_depth,
                        include_hidden,
                        ..ScanOptions::default()
                    };
                    scan_disk_streaming(&expanded, &opts, prog_clone, |tree| {
                        let _ = send.try_send(tree);
                    })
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
                            preview: previews.try_recv().ok().map(|tree| tree.compact(1_000)),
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
            AgentRequest::List { target } => {
                let outcome = list(&target);
                emit(&mut out, &AgentEvent::Listed { outcome })?;
            }
            AgentRequest::Execute { action } => {
                emit(
                    &mut out,
                    &AgentEvent::ActionResult {
                        outcome: action.check_remote().and_then(|()| execute(action)),
                    },
                )?;
            }
        }
    }
    Ok(())
}

fn request_lines_with_idle_timeout(timeout: u64) -> impl Iterator<Item = std::io::Result<String>> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut line = Vec::new();
        loop {
            let bytes = match input.fill_buf() {
                Ok([]) => {
                    if !line.is_empty() {
                        let _ = tx.send(Ok(Some(line)));
                    }
                    break;
                }
                Ok(bytes) => bytes,
                Err(err) => {
                    let _ = tx.send(Err(err));
                    break;
                }
            };
            let count = bytes.len();
            for part in bytes.split_inclusive(|b| *b == b'\n') {
                line.extend_from_slice(part);
                let complete = part.ends_with(b"\n").then(|| std::mem::take(&mut line));
                if tx.send(Ok(complete)).is_err() {
                    return;
                }
            }
            input.consume(count);
        }
    });
    std::iter::from_fn(move || {
        loop {
            let message = if timeout == 0 {
                rx.recv().ok()?
            } else {
                rx.recv_timeout(std::time::Duration::from_secs(timeout))
                    .ok()?
            };
            match message {
                Ok(None) => continue,
                Ok(Some(line)) => {
                    return Some(String::from_utf8(line).map_err(std::io::Error::other));
                }
                Err(err) => return Some(Err(err)),
            }
        }
    })
}

fn emit(out: &mut impl Write, event: &AgentEvent) -> Result<()> {
    let line = serde_json::to_string(event)?;
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
}

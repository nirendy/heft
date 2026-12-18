use super::expand_remote_tilde;
use anyhow::Result;
use heft_core::{
    HostId,
    protocol::{AgentEvent, AgentRequest, PROTOCOL_VERSION},
};
use heft_scanner::{
    LocalTelemetryCollector, ScanOptions, ScanProgress, execute, find_duplicates, scan_disk,
};
use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, atomic::Ordering};
use std::time::Instant;

pub(super) fn run_stdio() -> Result<()> {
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
                let snap = telemetry.collect(&HostId::LOCAL, "Remote")?;
                emit(
                    &mut out,
                    &AgentEvent::HelloAck {
                        version: PROTOCOL_VERSION,
                        host: snap.host,
                    },
                )?;
            }
            AgentRequest::Telemetry => {
                let snapshot = telemetry.collect(&HostId::LOCAL, "Remote")?;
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

fn emit(out: &mut impl Write, event: &AgentEvent) -> Result<()> {
    let line = serde_json::to_string(event)?;
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
}

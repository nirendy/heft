use super::expand_remote_tilde;
use anyhow::Result;
use heft_core::{
    HostId,
    action::{Action, ActionError, ActionOutcome, ActionProgress},
    protocol::{AgentEvent, AgentRequest, PROTOCOL_VERSION},
    resources::TelemetryDetail,
};
use heft_scanner::{
    LocalTelemetryCollector, ScanOptions, ScanProgress, execute, find_duplicates, list, scan_disk,
};
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, atomic::Ordering};
use std::time::{Duration, Instant};

const PROGRESS_EVERY: Duration = Duration::from_millis(250);

pub(super) fn run_stdio(idle_timeout_secs: u64) -> Result<()> {
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let mut telemetry = LocalTelemetryCollector::new()?;

    let mut inbox = Inbox::open(idle_timeout_secs);
    while let Some(line) = inbox.next_line() {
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
                let snapshot = telemetry.collect_with_detail(&HostId::LOCAL, "Remote", detail)?;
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
            AgentRequest::List { target } => {
                let outcome = list(&target);
                emit(&mut out, &AgentEvent::Listed { outcome })?;
            }
            AgentRequest::Execute { action } => {
                let progress = Arc::new(ActionProgress::new());
                inbox.start(action, progress.clone());
                let outcome = loop {
                    match inbox.action_news() {
                        ActionNews::Finished(outcome) => break outcome,
                        ActionNews::InputClosed => progress.cancel(),
                        ActionNews::Running => {
                            let amount = progress.amount();
                            let sent = emit(&mut out, &AgentEvent::ActionProgress { amount });
                            if sent.is_err() {
                                progress.cancel();
                            }
                        }
                    }
                };
                emit(&mut out, &AgentEvent::ActionResult { outcome })?;
            }
        }
    }
    Ok(())
}

enum Incoming {
    Line(std::io::Result<String>),
    PartOfLine,
    Closed,
    Finished(ActionOutcome),
}

enum ActionNews {
    Running,
    InputClosed,
    Finished(ActionOutcome),
}

struct Inbox {
    sender: SyncSender<Incoming>,
    incoming: Receiver<Incoming>,
    waiting: VecDeque<std::io::Result<String>>,
    is_closed: bool,
    idle: Option<Duration>,
}

impl Inbox {
    fn open(idle_timeout_secs: u64) -> Self {
        let (sender, incoming) = sync_channel(1);
        let input = sender.clone();
        std::thread::spawn(move || {
            read_lines(&input);
            let _ = input.send(Incoming::Closed);
        });
        Self {
            sender,
            incoming,
            waiting: VecDeque::new(),
            is_closed: false,
            idle: (idle_timeout_secs > 0).then(|| Duration::from_secs(idle_timeout_secs)),
        }
    }

    fn next_line(&mut self) -> Option<std::io::Result<String>> {
        if let Some(line) = self.waiting.pop_front() {
            return Some(line);
        }
        while !self.is_closed {
            let message = match self.idle {
                Some(idle) => self.incoming.recv_timeout(idle).ok()?,
                None => self.incoming.recv().ok()?,
            };
            match message {
                Incoming::Line(line) => return Some(line),
                Incoming::Closed => self.is_closed = true,
                Incoming::PartOfLine | Incoming::Finished(_) => {}
            }
        }
        None
    }

    fn start(&self, action: Action, progress: Arc<ActionProgress>) {
        if self.is_closed {
            progress.cancel();
        }
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let run = move || {
                action
                    .check_remote()
                    .and_then(|()| execute(action, &progress))
            };
            let outcome = std::thread::spawn(run)
                .join()
                .unwrap_or(Err(ActionError::Unconfirmed));
            let _ = sender.send(Incoming::Finished(outcome));
        });
    }

    fn action_news(&mut self) -> ActionNews {
        let started = Instant::now();
        loop {
            let left = PROGRESS_EVERY.saturating_sub(started.elapsed());
            match self.incoming.recv_timeout(left) {
                Ok(Incoming::Line(line)) => self.waiting.push_back(line),
                Ok(Incoming::PartOfLine) => {}
                Ok(Incoming::Closed) => {
                    self.is_closed = true;
                    return ActionNews::InputClosed;
                }
                Ok(Incoming::Finished(outcome)) => return ActionNews::Finished(outcome),
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                    return ActionNews::Running;
                }
            }
        }
    }
}

fn read_lines(sender: &SyncSender<Incoming>) {
    let text = |line| Incoming::Line(String::from_utf8(line).map_err(std::io::Error::other));
    let mut input = std::io::stdin().lock();
    let mut line = Vec::new();
    loop {
        let bytes = match input.fill_buf() {
            Ok([]) => {
                if !line.is_empty() {
                    let _ = sender.send(text(line));
                }
                return;
            }
            Ok(bytes) => bytes,
            Err(err) => {
                let _ = sender.send(Incoming::Line(Err(err)));
                return;
            }
        };
        let count = bytes.len();
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            line.extend_from_slice(part);
            let message = if part.ends_with(b"\n") {
                text(std::mem::take(&mut line))
            } else {
                Incoming::PartOfLine
            };
            if sender.send(message).is_err() {
                return;
            }
        }
        input.consume(count);
    }
}

fn emit(out: &mut impl Write, event: &AgentEvent) -> Result<()> {
    let line = serde_json::to_string(event)?;
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
}

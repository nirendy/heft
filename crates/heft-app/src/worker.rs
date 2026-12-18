use crossbeam_channel::{Receiver, Sender, unbounded};
use heft_core::cleanable::{CleanableFinding, detect_cleanables};
use heft_core::dupes::DuplicateReport;
use heft_core::resources::{ProcessInfo, TelemetrySnapshot};
use heft_core::snapshot::{
    HostSnapshot, SnapshotDiff, SnapshotMeta, SnapshotScope, diff_snapshots,
};
use heft_core::tree::DiskTree;
use heft_lenses::{CoverageAudit, LensConfig, LensEngine};
use heft_remote::hosts::HostProfile;
use heft_remote::provision::AgentStatus;
use heft_remote::transport::{HostTransport, build_transport};
use heft_scanner::actions::ActionOutcome;
use heft_scanner::disk::{ScanOptions, ScanProgress};
use heft_scanner::snapshots::SnapshotStore;
use heft_ui::tr;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotSlot {
    Baseline,
    Target,
    LoadIntoDisk,
}

pub enum WorkerCommand {
    RegisterHost(HostProfile),
    UnregisterHost(String),
    EnsureAgent {
        host_id: String,
    },
    StartDiskScan {
        host_id: String,
        path: String,
        options: ScanOptions,
        lens_cfg: LensConfig,
        progress: Arc<ScanProgress>,
    },
    PollTelemetry {
        host_id: String,
    },
    StartDupeScan {
        host_id: String,
        path: String,
        min_size: u64,
    },
    DeletePaths {
        host_id: String,
        paths: Vec<String>,
        permanent: bool,
    },
    SignalProcess {
        host_id: String,
        proc_info: ProcessInfo,
        force: bool,
    },
    RecomputeAudit {
        host_id: String,
        tree: Arc<DiskTree>,
        lens_cfg: LensConfig,
    },
    SetSnapshotsDir(PathBuf),
    ListSnapshots,
    SaveSnapshot {
        host_id: String,
        host_name: String,
        label: String,
        disk: Option<Arc<DiskTree>>,
        telemetry: Option<Box<TelemetrySnapshot>>,
        telemetry_history: Vec<TelemetrySnapshot>,
        scope: SnapshotScope,
        max_nodes: usize,
    },
    LoadSnapshot {
        id: String,
        slot: SnapshotSlot,
    },
    DeleteSnapshot {
        id: String,
    },
    RenameSnapshot {
        id: String,
        label: String,
    },
    TogglePinSnapshot {
        id: String,
    },
    ComputeDiff {
        pair: (String, String),
        before: Arc<HostSnapshot>,
        after: Arc<HostSnapshot>,
    },
}

pub enum WorkerEvent {
    AgentStatusUpdate {
        host_id: String,
        status: AgentStatus,
    },
    RemoteScanProgress {
        ticket: Arc<ScanProgress>,
        host_id: String,
        files: u64,
        bytes: u64,
        current_path: String,
    },
    DiskScanPartial {
        ticket: Arc<ScanProgress>,
        host_id: String,
        tree: Arc<DiskTree>,
    },
    DiskScanComplete {
        ticket: Arc<ScanProgress>,
        host_id: String,
        tree: Arc<DiskTree>,
        used_agent: bool,
        cleanables: Vec<CleanableFinding>,
        audit: Option<CoverageAudit>,
    },
    DiskScanError {
        ticket: Arc<ScanProgress>,
        host_id: String,
        message: String,
    },
    TelemetryUpdate {
        host_id: String,
        snapshot: TelemetrySnapshot,
        used_agent: bool,
    },
    TelemetryError {
        host_id: String,
        message: String,
    },
    DupeScanComplete {
        host_id: String,
        report: DuplicateReport,
    },
    DupeScanError {
        host_id: String,
        message: String,
    },
    ActionComplete {
        host_id: String,
        outcome: ActionOutcome,
        refresh_telemetry: bool,
    },
    AuditReady {
        tree: Arc<DiskTree>,
        host_id: String,
        audit: CoverageAudit,
    },
    SnapshotsListed(Vec<SnapshotMeta>),
    SnapshotSaved(SnapshotMeta),
    SnapshotLoaded {
        slot: SnapshotSlot,
        snapshot: Arc<HostSnapshot>,
    },
    SnapshotDeleted(String),
    SnapshotError(String),
    DiffComputed((String, String), Arc<SnapshotDiff>),
}

pub struct WorkerHandle {
    pub tx: Sender<WorkerCommand>,
    pub rx: Receiver<WorkerEvent>,
}

pub fn spawn_worker(
    initial_hosts: Vec<HostProfile>,
    initial_snapshots_dir: PathBuf,
    ctx: egui::Context,
) -> WorkerHandle {
    let (cmd_tx, cmd_rx) = unbounded::<WorkerCommand>();
    let (evt_tx, evt_rx) = unbounded::<WorkerEvent>();

    let mut clients: HashMap<String, Arc<dyn HostTransport>> = initial_hosts
        .into_iter()
        .map(|h| (h.id.clone(), build_transport(&h)))
        .collect();

    let mut snapshots_dir = initial_snapshots_dir;

    std::thread::spawn(move || {
        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                WorkerCommand::RegisterHost(profile) => {
                    clients.insert(profile.id.clone(), build_transport(&profile));
                }
                WorkerCommand::UnregisterHost(host_id) => {
                    clients.remove(&host_id);
                }
                WorkerCommand::SetSnapshotsDir(dir) => {
                    snapshots_dir = dir;
                }
                WorkerCommand::EnsureAgent { host_id } => {
                    let Some(client) = clients.get(&host_id).cloned() else {
                        continue;
                    };
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        let _ = evt_tx.send(WorkerEvent::AgentStatusUpdate {
                            host_id: host_id.clone(),
                            status: AgentStatus::Installing(tr!(checking_remote_host).into()),
                        });
                        ctx.request_repaint();

                        let status = match client.ensure_agent(&mut |msg| {
                            let _ = evt_tx.send(WorkerEvent::AgentStatusUpdate {
                                host_id: host_id.clone(),
                                status: AgentStatus::Installing(msg.to_string()),
                            });
                            ctx.request_repaint();
                        }) {
                            Ok(st) => st,
                            Err(err) => AgentStatus::Fallback(err.to_string()),
                        };
                        let is_ready = matches!(status, AgentStatus::Ready(_));
                        let _ = evt_tx.send(WorkerEvent::AgentStatusUpdate {
                            host_id: host_id.clone(),
                            status,
                        });
                        if is_ready && let Ok(report) = client.poll_telemetry() {
                            let _ = evt_tx.send(WorkerEvent::TelemetryUpdate {
                                host_id,
                                snapshot: report.snapshot,
                                used_agent: report.used_agent,
                            });
                        }
                        ctx.request_repaint();
                    });
                }
                WorkerCommand::StartDiskScan {
                    host_id,
                    path,
                    options,
                    lens_cfg,
                    progress,
                } => {
                    let Some(client) = clients.get(&host_id).cloned() else {
                        continue;
                    };
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        let res = client.scan_disk(
                            &path,
                            &options,
                            progress.clone(),
                            &mut |files, bytes, cur| {
                                let _ = evt_tx.send(WorkerEvent::RemoteScanProgress {
                                    ticket: progress.clone(),
                                    host_id: host_id.clone(),
                                    files,
                                    bytes,
                                    current_path: cur.to_string(),
                                });
                                ctx.request_repaint();
                            },
                            &|partial_tree| {
                                let _ = evt_tx.send(WorkerEvent::DiskScanPartial {
                                    ticket: progress.clone(),
                                    host_id: host_id.clone(),
                                    tree: Arc::new(partial_tree),
                                });
                                ctx.request_repaint();
                            },
                        );

                        match res {
                            Ok(report) => {
                                let full_tree = Arc::new(report.tree);
                                let cleanables =
                                    detect_cleanables(&full_tree, Some(&lens_cfg.home));
                                let _ = evt_tx.send(WorkerEvent::DiskScanComplete {
                                    ticket: progress.clone(),
                                    host_id: host_id.clone(),
                                    tree: full_tree.clone(),
                                    used_agent: report.used_agent,
                                    cleanables,
                                    audit: None,
                                });
                                ctx.request_repaint();
                                if let Ok(engine) = LensEngine::new(lens_cfg) {
                                    let audit = engine.audit_disk(&full_tree);
                                    let _ = evt_tx.send(WorkerEvent::AuditReady {
                                        host_id,
                                        tree: full_tree,
                                        audit,
                                    });
                                    ctx.request_repaint();
                                }
                            }
                            Err(err) => {
                                let _ = evt_tx.send(WorkerEvent::DiskScanError {
                                    ticket: progress.clone(),
                                    host_id,
                                    message: err.to_string(),
                                });
                                ctx.request_repaint();
                            }
                        }
                    });
                }
                WorkerCommand::PollTelemetry { host_id } => {
                    let Some(client) = clients.get(&host_id).cloned() else {
                        continue;
                    };
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        match client.poll_telemetry() {
                            Ok(report) => {
                                let _ = evt_tx.send(WorkerEvent::TelemetryUpdate {
                                    host_id,
                                    snapshot: report.snapshot,
                                    used_agent: report.used_agent,
                                });
                            }
                            Err(err) => {
                                let _ = evt_tx.send(WorkerEvent::TelemetryError {
                                    host_id,
                                    message: err.to_string(),
                                });
                            }
                        }
                        ctx.request_repaint();
                    });
                }
                WorkerCommand::StartDupeScan {
                    host_id,
                    path,
                    min_size,
                } => {
                    let Some(client) = clients.get(&host_id).cloned() else {
                        continue;
                    };
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        match client.find_dupes(&path, min_size) {
                            Ok(report) => {
                                let _ =
                                    evt_tx.send(WorkerEvent::DupeScanComplete { host_id, report });
                            }
                            Err(err) => {
                                let _ = evt_tx.send(WorkerEvent::DupeScanError {
                                    host_id,
                                    message: err.to_string(),
                                });
                            }
                        }
                        ctx.request_repaint();
                    });
                }
                WorkerCommand::DeletePaths {
                    host_id,
                    paths,
                    permanent,
                } => {
                    let Some(client) = clients.get(&host_id).cloned() else {
                        continue;
                    };
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        let outcome = match client.delete_paths(&paths, permanent) {
                            Ok(o) => o,
                            Err(err) => ActionOutcome {
                                ok: false,
                                message: err.to_string(),
                                freed_bytes: 0,
                            },
                        };
                        let _ = evt_tx.send(WorkerEvent::ActionComplete {
                            host_id,
                            outcome,
                            refresh_telemetry: false,
                        });
                        ctx.request_repaint();
                    });
                }
                WorkerCommand::SignalProcess {
                    host_id,
                    proc_info,
                    force,
                } => {
                    let Some(client) = clients.get(&host_id).cloned() else {
                        continue;
                    };
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        let outcome = match client.signal_process(&proc_info, force) {
                            Ok(o) => o,
                            Err(err) => ActionOutcome {
                                ok: false,
                                message: err.to_string(),
                                freed_bytes: 0,
                            },
                        };
                        let _ = evt_tx.send(WorkerEvent::ActionComplete {
                            host_id,
                            outcome,
                            refresh_telemetry: true,
                        });
                        ctx.request_repaint();
                    });
                }
                WorkerCommand::RecomputeAudit {
                    host_id,
                    tree,
                    lens_cfg,
                } => {
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        if let Ok(engine) = LensEngine::new(lens_cfg) {
                            let audit = engine.audit_disk(&tree);
                            let _ = evt_tx.send(WorkerEvent::AuditReady {
                                host_id,
                                tree,
                                audit,
                            });
                            ctx.request_repaint();
                        }
                    });
                }
                WorkerCommand::ListSnapshots => {
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    let dir = snapshots_dir.clone();
                    std::thread::spawn(move || {
                        match SnapshotStore::at(dir).and_then(|s| s.list(None)) {
                            Ok(list) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotsListed(list));
                            }
                            Err(err) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
                        ctx.request_repaint();
                    });
                }
                WorkerCommand::SaveSnapshot {
                    host_id,
                    host_name,
                    label,
                    disk,
                    telemetry,
                    telemetry_history,
                    scope,
                    max_nodes,
                } => {
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    let dir = snapshots_dir.clone();
                    std::thread::spawn(move || {
                        let res = SnapshotStore::at(dir).and_then(|store| {
                            let snap = HostSnapshot::capture(
                                host_id,
                                host_name,
                                label,
                                heft_core::snapshot::CaptureData {
                                    disk: disk.as_deref(),
                                    telemetry: telemetry.map(|sample| *sample),
                                    telemetry_history,
                                },
                                scope,
                                max_nodes,
                            );
                            let meta = store.save(&snap)?;
                            let list = store.list(None)?;
                            Ok((meta, list))
                        });
                        match res {
                            Ok((meta, list)) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotSaved(meta));
                                let _ = evt_tx.send(WorkerEvent::SnapshotsListed(list));
                            }
                            Err(err) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
                        ctx.request_repaint();
                    });
                }
                WorkerCommand::LoadSnapshot { id, slot } => {
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    let dir = snapshots_dir.clone();
                    std::thread::spawn(move || {
                        match SnapshotStore::at(dir).and_then(|s| s.load(&id)) {
                            Ok(snap) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotLoaded {
                                    slot,
                                    snapshot: Arc::new(snap),
                                });
                            }
                            Err(err) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
                        ctx.request_repaint();
                    });
                }
                WorkerCommand::DeleteSnapshot { id } => {
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    let dir = snapshots_dir.clone();
                    std::thread::spawn(move || {
                        let res = SnapshotStore::at(dir).and_then(|s| {
                            s.delete(&id)?;
                            s.list(None)
                        });
                        match res {
                            Ok(list) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotDeleted(id));
                                let _ = evt_tx.send(WorkerEvent::SnapshotsListed(list));
                            }
                            Err(err) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
                        ctx.request_repaint();
                    });
                }
                WorkerCommand::RenameSnapshot { id, label } => {
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    let dir = snapshots_dir.clone();
                    std::thread::spawn(move || {
                        let res = SnapshotStore::at(dir).and_then(|s| {
                            s.rename(&id, &label)?;
                            s.list(None)
                        });
                        match res {
                            Ok(list) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotsListed(list));
                            }
                            Err(err) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
                        ctx.request_repaint();
                    });
                }
                WorkerCommand::TogglePinSnapshot { id } => {
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    let dir = snapshots_dir.clone();
                    std::thread::spawn(move || {
                        let res = SnapshotStore::at(dir).and_then(|s| {
                            s.toggle_pin(&id)?;
                            s.list(None)
                        });
                        match res {
                            Ok(list) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotsListed(list));
                            }
                            Err(err) => {
                                let _ = evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
                        ctx.request_repaint();
                    });
                }
                WorkerCommand::ComputeDiff {
                    pair,
                    before,
                    after,
                } => {
                    let evt_tx = evt_tx.clone();
                    let ctx = ctx.clone();
                    std::thread::spawn(move || {
                        let diff = diff_snapshots(&before, &after);
                        let _ = evt_tx.send(WorkerEvent::DiffComputed(pair, Arc::new(diff)));
                        ctx.request_repaint();
                    });
                }
            }
        }
    });

    WorkerHandle {
        tx: cmd_tx,
        rx: evt_rx,
    }
}

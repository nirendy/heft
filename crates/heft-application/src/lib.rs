pub mod comparison;
pub use scan::{ScanChange, ScanFailure, ScanRequest, ScanState, ScanUpdate};
#[cfg(feature = "diagnostics")]
pub mod diagnostics;
mod scan;
use crossbeam_channel::{Receiver, Sender, unbounded};
use heft_core::HostId;
use heft_core::action::{Action, ActionOutcome};

use heft_core::dupes::DuplicateReport;
use heft_core::resources::TelemetrySnapshot;
use heft_core::snapshot::{HostSnapshot, SnapshotMeta, SnapshotScope};
use heft_core::tree::DiskTree;
use heft_lenses::LensConfig;
use heft_remote::AgentStatus;
use heft_remote::HostProfile;
use heft_remote::{HostTransport, build_transport};

use heft_scanner::{BudgetExceeded, SnapshotStore, SnapshotUsage};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

pub enum WorkerCommand<Approval> {
    RegisterHost(HostProfile),
    UnregisterHost(HostId),
    EnsureAgent {
        operation: heft_remote::AgentOperation,
        host_id: HostId,
    },
    StartDiskScan(ScanRequest),
    PollTelemetry {
        host_id: HostId,
    },
    StartDupeScan {
        host_id: HostId,
        path: String,
        min_size: u64,
    },
    Execute(Approval),
    RecomputeAudit {
        host_id: HostId,
        tree: Arc<DiskTree>,
        lens_cfg: LensConfig,
    },
    SetSnapshotsDir(PathBuf),
    ListSnapshots,
    SaveSnapshot {
        host_id: HostId,
        host_name: String,
        label: String,
        disk: Option<Arc<DiskTree>>,
        telemetry: Option<Box<TelemetrySnapshot>>,
        telemetry_history: Vec<TelemetrySnapshot>,
        scope: SnapshotScope,
        max_nodes: usize,
        budget: heft_core::snapshot::SnapshotBudget,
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
}

pub enum WorkerEvent {
    AgentStatusUpdate {
        host_id: HostId,
        status: AgentStatus,
    },
    Scan {
        host_id: HostId,
        update: ScanUpdate,
    },
    TelemetryUpdate {
        host_id: HostId,
        snapshot: TelemetrySnapshot,
        used_agent: bool,
    },
    TelemetryError {
        host_id: HostId,
        message: String,
    },
    DupeScanComplete {
        host_id: HostId,
        report: DuplicateReport,
    },
    DupeScanError {
        host_id: HostId,
        message: String,
    },
    ActionComplete {
        host_id: HostId,
        outcome: ActionOutcome,
    },
    SnapshotsListed(Vec<SnapshotMeta>, SnapshotUsage),
    SnapshotSaved(SnapshotMeta, usize),
    SnapshotLimitReached(u64),
    SnapshotDeleted(String),
    SnapshotError(String),
}

pub struct WorkerHandle<Approval> {
    pub tx: Sender<WorkerCommand<Approval>>,
    pub rx: Receiver<WorkerEvent>,
}

pub fn spawn_worker<Approval: Into<(HostId, Action)> + Send + 'static>(
    initial_hosts: Vec<HostProfile>,
    initial_snapshots_dir: PathBuf,
    notify: impl Fn() + Clone + Send + Sync + 'static,
) -> WorkerHandle<Approval> {
    let (cmd_tx, cmd_rx) = unbounded::<WorkerCommand<Approval>>();
    let (evt_tx, evt_rx) = unbounded::<WorkerEvent>();

    let evt_tx = Events {
        sender: evt_tx,
        notify,
    };
    let mut clients: HashMap<HostId, Arc<dyn HostTransport>> = initial_hosts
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
                WorkerCommand::EnsureAgent { host_id, operation } => {
                    let Some(client) = clients.get(&host_id).cloned() else {
                        continue;
                    };
                    let evt_tx = evt_tx.clone();
                    std::thread::spawn(move || {
                        let status = match client.ensure_agent(operation, &mut |phase| {
                            evt_tx.send(WorkerEvent::AgentStatusUpdate {
                                host_id: host_id.clone(),
                                status: AgentStatus::Installing(phase),
                            });
                        }) {
                            Ok(st) => st,
                            Err(err) => AgentStatus::Fallback(err.to_string()),
                        };
                        let is_ready = matches!(status, AgentStatus::Ready(_));
                        evt_tx.send(WorkerEvent::AgentStatusUpdate {
                            host_id: host_id.clone(),
                            status,
                        });
                        if is_ready
                            && operation == heft_remote::AgentOperation::Install
                            && let Ok(report) = client.poll_telemetry()
                        {
                            evt_tx.send(WorkerEvent::TelemetryUpdate {
                                host_id,
                                snapshot: report.snapshot,
                                used_agent: report.used_agent,
                            });
                        }
                    });
                }
                WorkerCommand::StartDiskScan(request) => {
                    let host_id = request.host_id.clone();
                    let client = clients.get(&host_id).cloned();
                    let events = evt_tx.clone();
                    request.dispatch(client, move |update| {
                        events.send(WorkerEvent::Scan {
                            host_id: host_id.clone(),
                            update,
                        })
                    });
                }
                WorkerCommand::PollTelemetry { host_id } => {
                    let Some(client) = clients.get(&host_id).cloned() else {
                        continue;
                    };
                    let evt_tx = evt_tx.clone();
                    std::thread::spawn(move || match client.poll_telemetry() {
                        Ok(report) => {
                            evt_tx.send(WorkerEvent::TelemetryUpdate {
                                host_id,
                                snapshot: report.snapshot,
                                used_agent: report.used_agent,
                            });
                        }
                        Err(err) => {
                            evt_tx.send(WorkerEvent::TelemetryError {
                                host_id,
                                message: err.to_string(),
                            });
                        }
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
                    std::thread::spawn(move || match client.find_dupes(&path, min_size) {
                        Ok(report) => {
                            evt_tx.send(WorkerEvent::DupeScanComplete { host_id, report });
                        }
                        Err(err) => {
                            evt_tx.send(WorkerEvent::DupeScanError {
                                host_id,
                                message: err.to_string(),
                            });
                        }
                    });
                }
                WorkerCommand::Execute(approved) => {
                    let (host_id, action) = approved.into();
                    let client = clients.get(&host_id).cloned();
                    let evt_tx = evt_tx.clone();
                    std::thread::spawn(move || {
                        let outcome = client
                            .ok_or(heft_core::action::ActionError::Unconfirmed)
                            .and_then(|host| host.execute(action));
                        evt_tx.send(WorkerEvent::ActionComplete { host_id, outcome });
                    });
                }
                WorkerCommand::RecomputeAudit {
                    host_id,
                    tree,
                    lens_cfg,
                } => {
                    let evt_tx = evt_tx.clone();
                    std::thread::spawn(move || {
                        if let Some(update) = ScanUpdate::audit(tree, lens_cfg) {
                            evt_tx.send(WorkerEvent::Scan { host_id, update });
                        }
                    });
                }
                WorkerCommand::ListSnapshots => {
                    let evt_tx = evt_tx.clone();
                    let dir = snapshots_dir.clone();
                    std::thread::spawn(move || {
                        match SnapshotStore::at(dir).and_then(|s| s.inventory()) {
                            Ok((list, usage)) => {
                                evt_tx.send(WorkerEvent::SnapshotsListed(list, usage));
                            }
                            Err(err) => {
                                evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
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
                    budget,
                } => {
                    let evt_tx = evt_tx.clone();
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
                            let (meta, removed) = store.save_with_budget(&snap, budget)?;
                            Ok((meta, removed, store.inventory()?))
                        });
                        match res {
                            Ok((meta, removed, (list, usage))) => {
                                evt_tx.send(WorkerEvent::SnapshotSaved(meta, removed));
                                evt_tx.send(WorkerEvent::SnapshotsListed(list, usage));
                            }
                            Err(err) => {
                                if let Some(limit) = err.downcast_ref::<BudgetExceeded>() {
                                    evt_tx.send(WorkerEvent::SnapshotLimitReached(
                                        limit.required_bytes,
                                    ));
                                } else {
                                    evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                                }
                            }
                        }
                    });
                }
                WorkerCommand::DeleteSnapshot { id } => {
                    let evt_tx = evt_tx.clone();
                    let dir = snapshots_dir.clone();
                    std::thread::spawn(move || {
                        let res = SnapshotStore::at(dir).and_then(|s| {
                            s.delete(&id)?;
                            s.inventory()
                        });
                        match res {
                            Ok((list, usage)) => {
                                evt_tx.send(WorkerEvent::SnapshotDeleted(id));
                                evt_tx.send(WorkerEvent::SnapshotsListed(list, usage));
                            }
                            Err(err) => {
                                evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
                    });
                }
                WorkerCommand::RenameSnapshot { id, label } => {
                    let evt_tx = evt_tx.clone();
                    let dir = snapshots_dir.clone();
                    std::thread::spawn(move || {
                        let res = SnapshotStore::at(dir).and_then(|s| {
                            s.rename(&id, &label)?;
                            s.inventory()
                        });
                        match res {
                            Ok((list, usage)) => {
                                evt_tx.send(WorkerEvent::SnapshotsListed(list, usage));
                            }
                            Err(err) => {
                                evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
                    });
                }
                WorkerCommand::TogglePinSnapshot { id } => {
                    let evt_tx = evt_tx.clone();
                    let dir = snapshots_dir.clone();
                    std::thread::spawn(move || {
                        let res = SnapshotStore::at(dir).and_then(|s| {
                            s.toggle_pin(&id)?;
                            s.inventory()
                        });
                        match res {
                            Ok((list, usage)) => {
                                evt_tx.send(WorkerEvent::SnapshotsListed(list, usage));
                            }
                            Err(err) => {
                                evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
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

#[derive(Clone)]
struct Events<F> {
    sender: Sender<WorkerEvent>,
    notify: F,
}

impl<F: Fn()> Events<F> {
    fn send(&self, event: WorkerEvent) {
        if self.sender.send(event).is_ok() {
            (self.notify)();
        }
    }
}

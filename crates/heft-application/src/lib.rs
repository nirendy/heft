pub mod alerts;
pub mod hub;
pub mod meters;
pub mod store;
pub use browse::{BrowseItem, BrowseReply, BrowseRequest, BrowseRow, MarkGroup, Place, RowSource};
pub use scan::{ScanChange, ScanFailure, ScanRequest, ScanState, ScanUpdate};
mod browse;
#[cfg(feature = "diagnostics")]
pub mod diagnostics;
mod scan;
use crossbeam_channel::{Receiver, Sender, unbounded};
use heft_core::HostId;
use heft_core::action::{Action, ActionOutcome};

use heft_core::dupes::DuplicateReport;
use heft_core::listing::ListError;
use heft_core::resources::{TelemetryDetail, TelemetrySnapshot};
use heft_core::snapshot::{
    HostSnapshot, SnapshotDiff, SnapshotMeta, SnapshotScope, diff_snapshots,
};
use heft_core::tree::DiskTree;
use heft_lenses::LensConfig;
use heft_remote::AgentStatus;
use heft_remote::HostProfile;
use heft_remote::{HostTransport, build_transport_with_hub};

use heft_scanner::SnapshotStore;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotSlot {
    Baseline,
    Target,
    LoadIntoDisk,
}

pub enum WorkerCommand<Approval> {
    RegisterHost(HostProfile),
    UnregisterHost(HostId),
    EnsureAgent {
        host_id: HostId,
    },
    StartDiskScan(ScanRequest),
    Browse(BrowseRequest),
    PollTelemetry {
        detail: TelemetryDetail,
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
    CheckingAgent {
        host_id: HostId,
    },
    AgentStatusUpdate {
        host_id: HostId,
        status: AgentStatus,
    },
    Scan {
        host_id: HostId,
        update: ScanUpdate,
    },
    Browsed {
        host_id: HostId,
        ticket: u64,
        home: Option<String>,
        reply: Box<Result<BrowseReply, ListError>>,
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

pub struct WorkerHandle<Approval> {
    pub tx: Sender<WorkerCommand<Approval>>,
    pub rx: Receiver<WorkerEvent>,
}

pub fn spawn_worker<Approval: Into<(HostId, Action)> + Send + 'static>(
    initial_hosts: Vec<HostProfile>,
    initial_snapshots_dir: PathBuf,
    hub_url: Option<String>,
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
        .map(|h| {
            (
                h.id.clone(),
                build_transport_with_hub(&h, hub_url.as_deref()),
            )
        })
        .collect();

    let mut snapshots_dir = initial_snapshots_dir;
    let browsing = Arc::new(browse::BrowseCache::default());

    std::thread::spawn(move || {
        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                WorkerCommand::RegisterHost(profile) => {
                    clients.insert(
                        profile.id.clone(),
                        build_transport_with_hub(&profile, hub_url.as_deref()),
                    );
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
                    std::thread::spawn(move || {
                        evt_tx.send(WorkerEvent::CheckingAgent {
                            host_id: host_id.clone(),
                        });

                        let status = match client.ensure_agent(&mut |msg| {
                            evt_tx.send(WorkerEvent::AgentStatusUpdate {
                                host_id: host_id.clone(),
                                status: AgentStatus::Installing(msg.to_string()),
                            });
                        }) {
                            Ok(st) => st,
                            Err(err) => AgentStatus::Fallback(err.to_string()),
                        };

                        evt_tx.send(WorkerEvent::AgentStatusUpdate { host_id, status });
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
                WorkerCommand::Browse(mut request) => {
                    let client = clients.get(&request.host_id).cloned();
                    let browsing = browsing.clone();
                    let evt_tx = evt_tx.clone();
                    std::thread::spawn(move || {
                        let home = client
                            .as_ref()
                            .and_then(|host| request.learn_home(host.as_ref()));
                        let reply = client
                            .ok_or(ListError::Unavailable)
                            .and_then(|host| request.run(host.as_ref(), &browsing));
                        evt_tx.send(WorkerEvent::Browsed {
                            host_id: request.host_id,
                            ticket: request.ticket,
                            home,
                            reply: Box::new(reply),
                        });
                    });
                }
                WorkerCommand::PollTelemetry { host_id, detail } => {
                    let Some(client) = clients.get(&host_id).cloned() else {
                        continue;
                    };
                    let evt_tx = evt_tx.clone();
                    std::thread::spawn(move || match client.poll_telemetry(detail) {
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
                        match SnapshotStore::at(dir).and_then(|s| s.list(None)) {
                            Ok(list) => {
                                evt_tx.send(WorkerEvent::SnapshotsListed(list));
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
                            let meta = store.save(&snap)?;
                            let list = store.list(None)?;
                            Ok((meta, list))
                        });
                        match res {
                            Ok((meta, list)) => {
                                evt_tx.send(WorkerEvent::SnapshotSaved(meta));
                                evt_tx.send(WorkerEvent::SnapshotsListed(list));
                            }
                            Err(err) => {
                                evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
                    });
                }
                WorkerCommand::LoadSnapshot { id, slot } => {
                    let evt_tx = evt_tx.clone();
                    let dir = snapshots_dir.clone();
                    std::thread::spawn(move || {
                        match SnapshotStore::at(dir).and_then(|s| s.load(&id)) {
                            Ok(snap) => {
                                evt_tx.send(WorkerEvent::SnapshotLoaded {
                                    slot,
                                    snapshot: Arc::new(snap),
                                });
                            }
                            Err(err) => {
                                evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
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
                            s.list(None)
                        });
                        match res {
                            Ok(list) => {
                                evt_tx.send(WorkerEvent::SnapshotDeleted(id));
                                evt_tx.send(WorkerEvent::SnapshotsListed(list));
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
                            s.list(None)
                        });
                        match res {
                            Ok(list) => {
                                evt_tx.send(WorkerEvent::SnapshotsListed(list));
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
                            s.list(None)
                        });
                        match res {
                            Ok(list) => {
                                evt_tx.send(WorkerEvent::SnapshotsListed(list));
                            }
                            Err(err) => {
                                evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                            }
                        }
                    });
                }
                WorkerCommand::ComputeDiff {
                    pair,
                    before,
                    after,
                } => {
                    let evt_tx = evt_tx.clone();
                    std::thread::spawn(move || {
                        let diff = diff_snapshots(&before, &after);
                        evt_tx.send(WorkerEvent::DiffComputed(pair, Arc::new(diff)));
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

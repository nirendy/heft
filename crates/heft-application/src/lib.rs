mod activity;
pub mod alerts;
pub mod hub;
pub mod monitor;
pub mod store;
pub use activity::{ActivityPoint, ActivityUse, SMALLER_PROCESSES};
pub use browse::{BrowseItem, BrowseReply, BrowseRequest, BrowseRow, MarkGroup, Place, RowSource};
pub use compare::{Change, Comparison};
pub use forecast::{Amounts, ForecastPoint, ScanPace, StoragePlan};
pub use free_space::{FreeSpace, FreeSpaceUse, RecordedHost};
pub use patterns::{
    ActivityHistory, AppChange, ComparedWith, Drift, Patterns, StretchUse, UnusualStretch,
    UsualHour, UsualUse,
};
pub use scan::{ScanChange, ScanFailure, ScanRequest, ScanState, ScanUpdate};
pub use storage::{Keep, Saved, SavedKind, StorageRules, StorageUse};
mod browse;
mod compare;
#[cfg(feature = "diagnostics")]
pub mod diagnostics;
mod forecast;
mod free_space;
mod patterns;
mod scan;
mod storage;
use crossbeam_channel::{Receiver, Sender, unbounded};
use heft_core::HostId;
use heft_core::action::{Action, ActionOutcome};

use heft_core::dupes::DuplicateReport;
use heft_core::listing::ListError;
use heft_core::resources::TelemetrySnapshot;
use heft_core::snapshot::{
    HostSnapshot, SnapshotDiff, SnapshotMeta, SnapshotScope, diff_snapshots,
};
use heft_core::tree::DiskTree;
use heft_lenses::LensConfig;
use heft_remote::AgentStatus;
use heft_remote::HostProfile;
use heft_remote::{HostTransport, build_transport_with_hub};

use activity::ActivityLog;
use free_space::FreeSpaceLog;
use heft_core::resources::TelemetryDetail;
use heft_scanner::SnapshotStore;
use monitor::{Ask, Asker, Monitor, Reading};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const RECORD_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotSlot {
    Baseline,
    Target,
    LoadIntoDisk,
    TimeBar,
}

pub enum WorkerCommand<Approval> {
    RegisterHost(HostProfile),
    UnregisterHost(HostId),
    EnsureAgent {
        host_id: HostId,
    },
    StartDiskScan(ScanRequest),
    Browse(BrowseRequest),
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
    UseStorage {
        folder: PathBuf,
        rules: StorageRules,
    },
    MeasureStorage,
    ListSnapshots,
    ReadFreeSpace {
        host_id: HostId,
        close: Range<i64>,
    },
    ReadActivity {
        host_id: HostId,
        shown: Range<i64>,
    },
    ReadStretch {
        host_id: HostId,
        during: Range<i64>,
    },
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
    Telemetry(Reading),
    FreeSpaceRead {
        host_id: HostId,
        history: Vec<FreeSpace>,
    },
    ActivityRead {
        host_id: HostId,
        history: ActivityHistory,
    },
    StretchRead {
        host_id: HostId,
        during: Range<i64>,
        used: StretchUse,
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
    SnapshotsTidied(Vec<String>),
    StorageRulesApplied,
    StorageMeasured(StorageUse),
    SnapshotError(String),
    SnapshotUnreadable {
        id: String,
        message: String,
    },
    DiffComputed((String, String), Arc<SnapshotDiff>),
}

pub struct WorkerHandle<Approval> {
    pub tx: Sender<WorkerCommand<Approval>>,
    pub rx: Receiver<WorkerEvent>,
    pub telemetry: Asker,
    pub monitor: Arc<Monitor>,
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

    let monitor = Arc::new(Monitor::start());
    for (host_id, client) in &clients {
        monitor.connect(host_id.clone(), client.clone());
    }
    let readings = evt_tx.clone();
    let mut history_file = history_file_in(&initial_snapshots_dir);
    let free_space = Arc::new(FreeSpaceLog::at(&history_file));
    let activity = Arc::new(ActivityLog::at(&activity_file_in(&initial_snapshots_dir)));
    let note = {
        let (free_space, activity) = (free_space.clone(), activity.clone());
        move |reading: &Reading| {
            free_space.note(reading);
            activity.note(reading);
            reading.outcome.is_ok()
        }
    };
    let every_minute = Ask {
        every: RECORD_EVERY,
        detail: TelemetryDetail::Full,
    };
    let note_by_itself = note.clone();
    let recorder =
        Arc::new(monitor.asker(move |reading| note_by_itself(reading).then_some(every_minute)));
    let known_recorder = Arc::downgrade(&recorder);
    let telemetry = monitor.asker(move |reading| {
        if note(reading)
            && let Some(recorder) = known_recorder.upgrade()
        {
            recorder.ask(&reading.host_id, every_minute);
        }
        readings.send(WorkerEvent::Telemetry(reading.clone()));
        None
    });
    let connections = monitor.clone();
    let mut snapshots_dir = initial_snapshots_dir;
    let mut rules = StorageRules::default();
    let browsing = Arc::new(browse::BrowseCache::default());

    std::thread::spawn(move || {
        let _recorder = recorder;
        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                WorkerCommand::RegisterHost(profile) => {
                    let client = build_transport_with_hub(&profile, hub_url.as_deref());
                    connections.connect(profile.id.clone(), client.clone());
                    clients.insert(profile.id, client);
                }
                WorkerCommand::UnregisterHost(host_id) => {
                    connections.disconnect(&host_id);
                    clients.remove(&host_id);
                }
                WorkerCommand::UseStorage {
                    folder,
                    rules: wanted,
                } => {
                    rules = wanted;
                    if folder != snapshots_dir {
                        history_file = history_file_in(&folder);
                        free_space.move_to(&history_file);
                        activity.move_to(&activity_file_in(&folder));
                        snapshots_dir = folder;
                    }
                    let evt_tx = evt_tx.clone();
                    let dir = snapshots_dir.clone();
                    let free_space = free_space.clone();
                    let activity = activity.clone();
                    std::thread::spawn(move || {
                        tidy_snapshots(dir, &rules, &evt_tx);
                        let longest = rules.free_space.longest_age_ms();
                        let longest_activity = rules.activity_history.longest_age_ms();
                        let applied = [
                            free_space.keep_for(longest, now_ms()),
                            activity.keep_for(longest_activity, now_ms()),
                        ];
                        for err in applied.into_iter().filter_map(Result::err) {
                            evt_tx.send(WorkerEvent::SnapshotError(err.to_string()));
                        }
                        evt_tx.send(WorkerEvent::StorageRulesApplied);
                    });
                }
                WorkerCommand::MeasureStorage => {
                    let evt_tx = evt_tx.clone();
                    let dir = snapshots_dir.clone();
                    let free_space = free_space.clone();
                    let history_file = history_file.clone();
                    let activity = activity.clone();
                    std::thread::spawn(move || {
                        let free_space = free_space.measure(&history_file, now_ms());
                        let activity = activity.measure(now_ms());
                        evt_tx.send(match StorageUse::measure(dir, free_space, activity) {
                            Ok(usage) => WorkerEvent::StorageMeasured(usage),
                            Err(err) => WorkerEvent::SnapshotError(err.to_string()),
                        });
                    });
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
                WorkerCommand::ReadFreeSpace { host_id, close } => {
                    let free_space = free_space.clone();
                    let evt_tx = evt_tx.clone();
                    std::thread::spawn(move || {
                        let history = free_space.read(&host_id, close);
                        evt_tx.send(WorkerEvent::FreeSpaceRead { host_id, history });
                    });
                }
                WorkerCommand::ReadActivity { host_id, shown } => {
                    let activity = activity.clone();
                    let evt_tx = evt_tx.clone();
                    std::thread::spawn(move || {
                        let history = activity.history(&host_id, shown, now_ms());
                        evt_tx.send(WorkerEvent::ActivityRead { host_id, history });
                    });
                }
                WorkerCommand::ReadStretch { host_id, during } => {
                    let activity = activity.clone();
                    let evt_tx = evt_tx.clone();
                    std::thread::spawn(move || {
                        let used = activity.stretch(&host_id, &during, now_ms());
                        evt_tx.send(WorkerEvent::StretchRead {
                            host_id,
                            during,
                            used,
                        });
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
                        let res = SnapshotStore::at(dir.clone()).and_then(|store| {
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
                                tidy_snapshots(dir, &rules, &evt_tx);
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
                        let loaded = SnapshotStore::at(dir).and_then(|store| {
                            let listed = store.load_meta(&id).map(|meta| meta.total_bytes).ok();
                            let snapshot = store.load(&id)?;
                            if listed != Some(snapshot.meta.total_bytes) {
                                evt_tx.send(WorkerEvent::SnapshotsListed(store.list(None)?));
                            }
                            Ok(snapshot)
                        });
                        match loaded {
                            Ok(snap) => {
                                evt_tx.send(WorkerEvent::SnapshotLoaded {
                                    slot,
                                    snapshot: Arc::new(snap),
                                });
                            }
                            Err(err) => {
                                let message = err.to_string();
                                evt_tx.send(WorkerEvent::SnapshotUnreadable { id, message });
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
        telemetry,
        monitor,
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

fn tidy_snapshots<F: Fn()>(dir: PathBuf, rules: &StorageRules, events: &Events<F>) {
    let tidied = SnapshotStore::at(dir).and_then(|store| {
        let removed = storage::tidy(&store, rules, now_ms())?;
        Ok((removed, store.list(None)?))
    });
    match tidied {
        Ok((removed, _)) if removed.is_empty() => {}
        Ok((removed, list)) => {
            events.send(WorkerEvent::SnapshotsTidied(removed));
            events.send(WorkerEvent::SnapshotsListed(list));
        }
        Err(err) => events.send(WorkerEvent::SnapshotError(err.to_string())),
    }
}

fn history_file_in(snapshots_dir: &Path) -> PathBuf {
    snapshots_dir.join("history.db")
}

fn activity_file_in(snapshots_dir: &Path) -> PathBuf {
    snapshots_dir.join("activity.db")
}

fn now_ms() -> i64 {
    let since_epoch = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    since_epoch.as_millis() as i64
}

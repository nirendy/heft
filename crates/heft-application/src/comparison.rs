use crossbeam_channel::{Receiver, Sender, bounded};
use heft_core::HostId;
use heft_core::resources::TelemetrySnapshot;
use heft_core::snapshot::{
    ChangeMetric, ChangeResource, ComparisonTarget, HostSnapshot, SnapshotDiff, compare_evidence,
};
use heft_core::tree::{DiskTree, VirtualTree};
use heft_lenses::{LensEngine, LensRoute, ProcessMetric};
use heft_scanner::SnapshotStore;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub struct SnapshotReader {
    send: Sender<Job>,
    pending: Receiver<Job>,
    active: Option<Active>,
}

pub enum Request {
    Open {
        id: String,
        host: HostId,
        resource: ChangeResource,
    },
    Compare {
        baseline: String,
        target: Target,
        view: Projection,
    },
    Project {
        diff: Arc<SnapshotDiff>,
        view: Projection,
    },
}

pub enum Target {
    Saved(String),
    Disk {
        label: String,
        tree: Arc<DiskTree>,
    },
    Sample {
        label: String,
        sample: Arc<TelemetrySnapshot>,
    },
}

#[derive(PartialEq, Eq)]
pub struct Selection {
    pub pair: Pair,
    pub revision: Option<u64>,
    pub metric: ChangeMetric,
    pub route: Option<LensRoute>,
}

#[derive(PartialEq, Eq)]
pub struct Pair {
    pub baseline: String,
    pub target: Option<String>,
    pub host: HostId,
    pub resource: ChangeResource,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Update {
    Unchanged,
    Defer,
    Refresh,
    Project,
    Replace,
}

impl Selection {
    pub fn update(&self, previous: Option<&Self>, busy: bool) -> Update {
        let Some(old) = previous else {
            return Update::Replace;
        };
        if self == old {
            return Update::Unchanged;
        }
        if self.pair != old.pair {
            return Update::Replace;
        }
        if self.revision == old.revision && !busy {
            return Update::Project;
        }
        if self.pair.target.is_none()
            && self.pair.resource != ChangeResource::Disk
            && self.revision.is_some()
            && old.revision.is_some()
            && self.metric == old.metric
            && self.route == old.route
        {
            return if busy { Update::Defer } else { Update::Refresh };
        }
        Update::Replace
    }
}

pub struct Projection {
    pub resource: ChangeResource,
    pub metric: ChangeMetric,
    pub lens: Option<(LensRoute, LensEngine)>,
    pub focus: Option<String>,
}

pub enum Evidence {
    Opened {
        snapshot: Box<HostSnapshot>,
        tree: Option<Arc<VirtualTree>>,
    },
    Compared {
        diff: Arc<SnapshotDiff>,
        tree: Arc<VirtualTree>,
        focus: usize,
        summary: Summary,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub growing: usize,
    pub shrinking: usize,
    pub cpu: Option<usize>,
    pub memory_up: Option<usize>,
    pub memory_down: Option<usize>,
}

#[derive(Debug, Clone)]
pub enum ReadError {
    Archive { id: String, diagnostic: String },
    Missing(ChangeResource),
    WrongHost,
    DifferentRoots,
    Interrupted,
}

type Outcome = Result<Evidence, ReadError>;

impl SnapshotReader {
    pub fn new(notify: impl Fn() + Send + 'static) -> Self {
        let (send, pending) = bounded::<Job>(1);
        let jobs = pending.clone();
        std::thread::spawn(move || {
            let mut baseline = None;
            for job in jobs {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    job.run(&mut baseline)
                }))
                .unwrap_or(Err(ReadError::Interrupted));
                if !job.cancelled() && job.reply.send(result).is_ok() {
                    notify();
                }
            }
        });
        Self {
            send,
            pending,
            active: None,
        }
    }

    pub fn start(&mut self, dir: PathBuf, revision: u64, request: Request) {
        self.cancel();
        let (reply, outcome) = bounded(1);
        let stop = Arc::new(AtomicBool::new(false));
        self.active = Some(Active {
            stop: stop.clone(),
            outcome,
        });
        let job = Job {
            request,
            dir,
            revision,
            stop,
            reply,
        };
        if let Err(error) = self.send.try_send(job) {
            let job = error.into_inner();
            let _ = job.reply.send(Err(ReadError::Interrupted));
        }
    }

    pub fn cancel(&mut self) {
        if let Some(active) = self.active.take() {
            active.stop.store(true, Ordering::Release);
        }
        let _ = self.pending.try_recv();
    }

    pub fn is_busy(&self) -> bool {
        self.active.is_some()
    }

    pub fn take(&mut self) -> Option<Outcome> {
        let result = self.active.as_ref()?.outcome.try_recv().ok()?;
        self.active = None;
        Some(result)
    }
}

impl Drop for SnapshotReader {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct Active {
    stop: Arc<AtomicBool>,
    outcome: Receiver<Outcome>,
}
struct Job {
    request: Request,
    dir: PathBuf,
    revision: u64,
    stop: Arc<AtomicBool>,
    reply: Sender<Outcome>,
}
struct Baseline {
    dir: PathBuf,
    revision: u64,
    snapshot: HostSnapshot,
}

impl Job {
    fn run(&self, cached: &mut Option<Baseline>) -> Outcome {
        self.check()?;
        match &self.request {
            Request::Open { id, host, resource } => {
                *cached = None;
                let mut snapshot = self.load(id, *resource)?;
                if snapshot.meta.host_id != *host {
                    return Err(ReadError::WrongHost);
                }
                if *resource != ChangeResource::Disk {
                    snapshot.disk = None;
                    for sample in snapshot
                        .telemetry_history
                        .iter_mut()
                        .chain(snapshot.telemetry.iter_mut())
                    {
                        if *resource == ChangeResource::Cpu {
                            sample
                                .processes
                                .sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct));
                        } else {
                            sample
                                .processes
                                .sort_by_key(|p| std::cmp::Reverse(p.effective_memory_bytes()));
                        }
                    }
                }
                self.check()?;
                let tree = snapshot
                    .disk
                    .as_ref()
                    .map(|disk| Arc::new(VirtualTree::from_disk_tree(disk, disk.root, 8)));
                Ok(Evidence::Opened {
                    snapshot: Box::new(snapshot),
                    tree,
                })
            }
            Request::Compare {
                baseline,
                target,
                view,
            } => {
                if cached.as_ref().is_none_or(|b| {
                    b.dir != self.dir
                        || b.revision != self.revision
                        || b.snapshot.meta.id != *baseline
                }) {
                    *cached = None;
                    *cached = Some(Baseline {
                        dir: self.dir.clone(),
                        revision: self.revision,
                        snapshot: self.load(baseline, view.resource)?,
                    });
                }
                let before = &cached.as_ref().ok_or(ReadError::Interrupted)?.snapshot;
                require(before, view.resource)?;
                self.check()?;
                let saved;
                let after = match target {
                    Target::Saved(id) => {
                        saved = self.load(id, view.resource)?;
                        ComparisonTarget::Saved(&saved)
                    }
                    Target::Disk { label, tree } if view.resource == ChangeResource::Disk => {
                        ComparisonTarget::LiveDisk { tree, label }
                    }
                    Target::Sample { label, sample } if view.resource != ChangeResource::Disk => {
                        ComparisonTarget::LiveSample { sample, label }
                    }
                    _ => return Err(ReadError::Missing(view.resource)),
                };
                if view.resource == ChangeResource::Disk {
                    let root = match &after {
                        ComparisonTarget::Saved(s) => s.disk.as_ref(),
                        ComparisonTarget::LiveDisk { tree, .. } => Some(*tree),
                        ComparisonTarget::LiveSample { .. } => None,
                    };
                    if before.disk.as_ref().map(|d| &d.root_path) != root.map(|d| &d.root_path) {
                        return Err(ReadError::DifferentRoots);
                    }
                }
                let diff =
                    compare_evidence(before, after, Some(view.resource), &|| self.cancelled())
                        .ok_or(ReadError::Interrupted)?;
                self.project(Arc::new(diff), view)
            }
            Request::Project { diff, view } => self.project(diff.clone(), view),
        }
    }

    fn load(&self, id: &str, resource: ChangeResource) -> Result<HostSnapshot, ReadError> {
        let snapshot = SnapshotStore::at(&self.dir)
            .and_then(|store| store.load_while(id, || !self.cancelled()))
            .map_err(|error| ReadError::Archive {
                id: id.to_owned(),
                diagnostic: error.to_string(),
            })?;
        if snapshot.meta.id != id {
            return Err(ReadError::Interrupted);
        }
        require(&snapshot, resource)?;
        Ok(snapshot)
    }

    fn project(&self, diff: Arc<SnapshotDiff>, view: &Projection) -> Outcome {
        self.check()?;
        let metric = view.metric;
        let tree = match (&view.lens, view.resource) {
            (None, ChangeResource::Disk) => {
                VirtualTree::project_changes(&diff, metric, 8, &|| self.cancelled())
                    .ok_or(ReadError::Interrupted)?
            }
            (None, resource) => VirtualTree::from_process_diff(&diff, resource, metric),
            (Some((route, engine)), ChangeResource::Disk) => {
                engine.project_diff(&diff, route, metric, 10)
            }
            (Some((route, engine)), resource) => engine.project_process_diff(
                &diff,
                route,
                if resource == ChangeResource::Cpu {
                    ProcessMetric::Cpu
                } else {
                    ProcessMetric::Memory
                },
                metric,
            ),
        };
        self.check()?;
        let focus = view
            .focus
            .as_deref()
            .and_then(|addr| tree.find_by_address(addr))
            .unwrap_or(tree.root);
        let processes = &diff.process_diffs;
        let growing = diff.entries.iter().filter(|e| e.delta_bytes > 0).count();
        let summary = Summary {
            growing,
            shrinking: diff.entries.len() - growing,
            cpu: (0..processes.len()).max_by(|&a, &b| {
                processes[a]
                    .delta_cpu_pct
                    .abs()
                    .total_cmp(&processes[b].delta_cpu_pct.abs())
            }),
            memory_up: (0..processes.len()).max_by_key(|&i| processes[i].delta_mem_bytes),
            memory_down: (0..processes.len()).min_by_key(|&i| processes[i].delta_mem_bytes),
        };
        Ok(Evidence::Compared {
            diff,
            tree: Arc::new(tree),
            focus,
            summary,
        })
    }

    fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    fn check(&self) -> Result<(), ReadError> {
        if self.cancelled() {
            Err(ReadError::Interrupted)
        } else {
            Ok(())
        }
    }
}

fn require(snapshot: &HostSnapshot, resource: ChangeResource) -> Result<(), ReadError> {
    let present = match resource {
        ChangeResource::Disk => snapshot.disk.is_some(),
        ChangeResource::Cpu => snapshot.meta.includes_cpu() && snapshot.telemetry.is_some(),
        ChangeResource::Memory => snapshot.meta.includes_memory() && snapshot.telemetry.is_some(),
    };
    present.then_some(()).ok_or(ReadError::Missing(resource))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_samples_wait_for_the_current_comparison_then_refresh_to_latest() {
        for resource in [ChangeResource::Cpu, ChangeResource::Memory] {
            let sample = |revision| Selection {
                pair: Pair {
                    baseline: "baseline".into(),
                    target: None,
                    host: HostId::LOCAL,
                    resource,
                },
                revision: Some(revision),
                metric: ChangeMetric::Growth,
                route: None,
            };
            let active = sample(1);
            let mut latest = sample(3);
            assert_eq!(sample(2).update(Some(&active), true), Update::Defer);
            assert_eq!(latest.update(Some(&active), true), Update::Defer);
            assert_eq!(latest.update(Some(&active), false), Update::Refresh);
            latest.pair.host = HostId::ssh("other");
            assert_eq!(latest.update(Some(&active), true), Update::Replace);
            latest.pair.host = HostId::LOCAL;
            latest.pair.baseline = "another".into();
            assert_eq!(latest.update(Some(&active), true), Update::Replace);
        }
    }
}

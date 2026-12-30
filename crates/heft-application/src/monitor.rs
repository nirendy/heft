use heft_core::HostId;
use heft_core::resources::{TelemetryDetail, TelemetrySnapshot};
use heft_remote::{HostTransport, TelemetryReport};
use parking_lot::{Condvar, Mutex};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    pub every: Duration,
    pub detail: TelemetryDetail,
}

impl Ask {
    pub fn now(detail: TelemetryDetail) -> Self {
        Self {
            every: Duration::ZERO,
            detail,
        }
    }

    fn or_sooner(self, other: Self) -> Self {
        Self {
            every: self.every.min(other.every),
            detail: richer(self.detail, other.detail),
        }
    }
}

fn richer(a: TelemetryDetail, b: TelemetryDetail) -> TelemetryDetail {
    if a == TelemetryDetail::Full { a } else { b }
}

#[derive(Debug, Clone)]
pub struct Reading {
    pub host_id: HostId,
    pub detail: TelemetryDetail,
    pub outcome: Result<Arc<TelemetrySnapshot>, String>,
    pub used_agent: bool,
}

type Listener = Arc<dyn Fn(&Reading) -> Option<Ask> + Send + Sync>;

#[derive(Default)]
struct Host {
    client: Option<Arc<dyn HostTransport>>,
    asks: HashMap<u64, Ask>,
    busy: bool,
    read: Option<Instant>,
    read_fully: Option<Instant>,
}

impl Host {
    fn due(&self, ask: &Ask, now: Instant) -> Instant {
        let last = match ask.detail {
            TelemetryDetail::Summary => self.read,
            TelemetryDetail::Full => self.read_fully,
        };
        last.map_or(now, |at| at + ask.every)
    }
}

#[derive(Default)]
struct State {
    hosts: HashMap<HostId, Host>,
    listeners: HashMap<u64, Listener>,
    askers: u64,
    stopped: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn ask(&self, asker: u64, host_id: &HostId, ask: Ask) {
        let mut state = self.state.lock();
        if !state.listeners.contains_key(&asker) {
            return;
        }
        let host = state.hosts.entry(host_id.clone()).or_default();
        let standing = host.asks.get(&asker).copied();
        let wanted = standing.map_or(ask, |standing| standing.or_sooner(ask));
        if standing != Some(wanted) {
            host.asks.insert(asker, wanted);
            self.changed.notify_one();
        }
    }
}

pub struct Monitor(Arc<Shared>);

impl Monitor {
    pub fn start() -> Self {
        let shared = Arc::new(Shared::default());
        let worker = Arc::clone(&shared);
        std::thread::spawn(move || run(&worker));
        Self(shared)
    }

    pub fn asker(
        &self,
        listener: impl Fn(&Reading) -> Option<Ask> + Send + Sync + 'static,
    ) -> Asker {
        let mut state = self.0.state.lock();
        state.askers += 1;
        let id = state.askers;
        state.listeners.insert(id, Arc::new(listener));
        Asker {
            id,
            shared: Arc::clone(&self.0),
        }
    }

    pub(crate) fn connect(&self, host_id: HostId, client: Arc<dyn HostTransport>) {
        let mut state = self.0.state.lock();
        state.hosts.entry(host_id).or_default().client = Some(client);
        self.0.changed.notify_one();
    }

    pub(crate) fn disconnect(&self, host_id: &HostId) {
        self.0.state.lock().hosts.remove(host_id);
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.0.state.lock().stopped = true;
        self.0.changed.notify_one();
    }
}

pub struct Asker {
    id: u64,
    shared: Arc<Shared>,
}

impl Asker {
    pub fn ask(&self, host_id: &HostId, ask: Ask) {
        self.shared.ask(self.id, host_id, ask);
    }
}

impl Drop for Asker {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock();
        state.listeners.remove(&self.id);
        for host in state.hosts.values_mut() {
            host.asks.remove(&self.id);
        }
    }
}

fn run(shared: &Arc<Shared>) {
    let mut state = shared.state.lock();
    while !state.stopped {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        for (host_id, host) in &mut state.hosts {
            let Some(client) = host.client.clone().filter(|_| !host.busy) else {
                continue;
            };
            let mut detail = None;
            for ask in host.asks.values() {
                let due = host.due(ask, now);
                if due <= now {
                    detail = Some(detail.map_or(ask.detail, |d| richer(d, ask.detail)));
                } else {
                    next = Some(next.map_or(due, |next| next.min(due)));
                }
            }
            if let Some(detail) = detail {
                host.busy = true;
                host.read = Some(now);
                if detail == TelemetryDetail::Full {
                    host.read_fully = Some(now);
                }
                let (shared, host_id) = (Arc::clone(shared), host_id.clone());
                std::thread::spawn(move || {
                    let report = client.poll_telemetry(detail);
                    deliver(&shared, host_id, detail, report);
                });
            }
        }
        match next {
            Some(next) => {
                shared.changed.wait_until(&mut state, next);
            }
            None => shared.changed.wait(&mut state),
        }
    }
}

fn deliver(
    shared: &Shared,
    host_id: HostId,
    detail: TelemetryDetail,
    report: anyhow::Result<TelemetryReport>,
) {
    let mut state = shared.state.lock();
    let mut answered = Vec::new();
    if let Some(host) = state.hosts.get_mut(&host_id) {
        host.busy = false;
        host.asks.retain(|id, ask| {
            let satisfied = richer(detail, ask.detail) == detail;
            if satisfied {
                answered.push(*id);
            }
            !satisfied
        });
    }
    let listeners: Vec<(u64, Listener)> = answered
        .iter()
        .filter_map(|id| Some((*id, state.listeners.get(id).cloned()?)))
        .collect();
    drop(state);
    shared.changed.notify_one();
    let used_agent = report.as_ref().is_ok_and(|report| report.used_agent);
    let reading = Reading {
        host_id,
        detail,
        outcome: report
            .map(|report| Arc::new(report.snapshot))
            .map_err(|error| error.to_string()),
        used_agent,
    };
    for (asker, listener) in listeners {
        if let Some(next) = listener(&reading) {
            shared.ask(asker, &reading.host_id, next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use crossbeam_channel::{Receiver, unbounded};
    use heft_core::action::{Action, ActionError, ActionOutcome};
    use heft_core::dupes::DuplicateReport;
    use heft_core::tree::DiskTree;
    use heft_remote::{AgentStatus, AgentTask, ScanReport};
    use heft_scanner::{ScanOptions, ScanProgress};

    const SOON: Duration = Duration::from_secs(10);
    const QUIET: Duration = Duration::from_millis(150);
    const LATER: Duration = Duration::from_secs(600);

    #[derive(Default)]
    struct FakeHost {
        polls: Mutex<Vec<TelemetryDetail>>,
        offline: bool,
    }

    impl HostTransport for FakeHost {
        fn poll_telemetry(&self, detail: TelemetryDetail) -> Result<TelemetryReport> {
            self.polls.lock().push(detail);
            anyhow::ensure!(!self.offline, "offline");
            Ok(TelemetryReport {
                snapshot: TelemetrySnapshot::default(),
                used_agent: true,
            })
        }
        fn ensure_agent(&self, _: AgentTask, _: &mut dyn FnMut(&str)) -> Result<AgentStatus> {
            Ok(AgentStatus::Unknown)
        }
        fn scan_disk(
            &self,
            _: &str,
            _: &ScanOptions,
            _: Arc<ScanProgress>,
            _: &mut dyn FnMut(u64, u64, &str),
            _: &(dyn Fn(DiskTree) + Send + Sync),
        ) -> Result<ScanReport> {
            anyhow::bail!("unused")
        }
        fn find_dupes(&self, _: &str, _: u64) -> Result<DuplicateReport> {
            anyhow::bail!("unused")
        }
        fn execute(&self, _: Action, _: &mut dyn FnMut(&str)) -> ActionOutcome {
            Err(ActionError::AgentRequired)
        }
    }

    fn listen(monitor: &Monitor) -> (Asker, Receiver<Reading>) {
        let (tx, rx) = unbounded();
        let asker = monitor.asker(move |reading| {
            let _ = tx.send(reading.clone());
            None
        });
        (asker, rx)
    }

    fn every(every: Duration, detail: TelemetryDetail) -> Ask {
        Ask { every, detail }
    }

    #[test]
    fn one_reading_answers_everyone_it_satisfies() {
        let monitor = Monitor::start();
        let host = Arc::new(FakeHost::default());
        let id = HostId::ssh("demo");
        let (window, seen_by_window) = listen(&monitor);
        let (meters, seen_by_meters) = listen(&monitor);
        window.ask(&id, Ask::now(TelemetryDetail::Full));
        meters.ask(&id, every(LATER, TelemetryDetail::Summary));
        monitor.connect(id.clone(), host.clone());
        assert_eq!(seen_by_window.recv_timeout(SOON).unwrap().host_id, id);
        seen_by_meters.recv_timeout(SOON).unwrap();
        assert_eq!(*host.polls.lock(), [TelemetryDetail::Full]);

        meters.ask(&id, Ask::now(TelemetryDetail::Summary));
        window.ask(&id, every(LATER, TelemetryDetail::Full));
        seen_by_meters.recv_timeout(SOON).unwrap();
        assert!(seen_by_window.recv_timeout(QUIET).is_err());
    }

    #[test]
    fn an_answered_ask_is_not_repeated_until_asked_again() {
        let monitor = Monitor::start();
        let host = Arc::new(FakeHost::default());
        let id = HostId::ssh("demo");
        monitor.connect(id.clone(), host.clone());
        let (asker, seen) = listen(&monitor);
        let often = every(Duration::from_millis(20), TelemetryDetail::Summary);
        asker.ask(&id, often);
        seen.recv_timeout(SOON).unwrap();
        assert!(seen.recv_timeout(QUIET).is_err());
        asker.ask(&id, often);
        seen.recv_timeout(SOON).unwrap();
        assert_eq!(host.polls.lock().len(), 2);
    }

    #[test]
    fn asking_again_can_only_bring_a_reading_forward() {
        let monitor = Monitor::start();
        let id = HostId::ssh("demo");
        monitor.connect(id.clone(), Arc::new(FakeHost::default()));
        let (asker, seen) = listen(&monitor);
        asker.ask(&id, Ask::now(TelemetryDetail::Full));
        seen.recv_timeout(SOON).unwrap();
        asker.ask(&id, every(LATER, TelemetryDetail::Summary));
        assert!(seen.recv_timeout(QUIET).is_err());
        asker.ask(&id, Ask::now(TelemetryDetail::Full));
        asker.ask(&id, every(LATER, TelemetryDetail::Summary));
        let detail = seen.recv_timeout(SOON).unwrap().detail;
        assert_eq!(detail, TelemetryDetail::Full);
    }

    #[test]
    fn a_listener_keeps_readings_coming_until_it_leaves() {
        let monitor = Monitor::start();
        let host = Arc::new(FakeHost::default());
        let id = HostId::ssh("demo");
        monitor.connect(id.clone(), host.clone());
        let (tx, seen) = unbounded();
        let asker = monitor.asker(move |_| {
            let _ = tx.send(());
            Some(every(Duration::from_millis(10), TelemetryDetail::Summary))
        });
        asker.ask(&id, Ask::now(TelemetryDetail::Summary));
        for _ in 0..5 {
            seen.recv_timeout(SOON).unwrap();
        }
        drop(asker);
        while seen.recv_timeout(SOON).is_ok() {}
        std::thread::sleep(QUIET);
        let polls = host.polls.lock().len();
        std::thread::sleep(QUIET);
        assert_eq!(host.polls.lock().len(), polls);
    }

    #[test]
    fn an_unreachable_host_answers_with_its_error() {
        let monitor = Monitor::start();
        let id = HostId::ssh("demo");
        let host = FakeHost {
            offline: true,
            ..Default::default()
        };
        monitor.connect(id.clone(), Arc::new(host));
        let (asker, seen) = listen(&monitor);
        asker.ask(&id, Ask::now(TelemetryDetail::Summary));
        let reading = seen.recv_timeout(SOON).unwrap();
        assert_eq!(reading.outcome.unwrap_err(), "offline");
    }
}

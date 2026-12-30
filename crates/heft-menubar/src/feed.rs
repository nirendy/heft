use crate::main_volume;
use heft_application::monitor::{Ask, Asker, Monitor, Reading};
use heft_core::resources::{DiskActivity, DiskVolumeInfo, TelemetryDetail, TelemetrySnapshot};
use heft_core::{HostId, Resource};
use heft_ui::meters::MeterRule;
use parking_lot::Mutex;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

const MAX_POINTS: usize = 90;
const FIRST_PROCESS_SAMPLE: Duration = Duration::from_millis(250);
const LINGER_MS: i64 = 30_000;
const LONGEST_RETRY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MeterPoint {
    pub at_ms: i64,
    pub cpu_pct: f32,
    pub memory_pct: f32,
    pub disk_pct: f32,
    pub received_per_sec: u64,
    pub sent_per_sec: u64,
    pub disk: Option<DiskActivity>,
    pub gpu_pct: f32,
}

impl From<&TelemetrySnapshot> for MeterPoint {
    fn from(sample: &TelemetrySnapshot) -> Self {
        let network = sample.network.unwrap_or_default();
        Self {
            at_ms: sample.timestamp_ms,
            cpu_pct: sample.cpu.total_pct,
            memory_pct: sample.memory.used_pct(),
            disk_pct: main_volume(sample).map_or(0.0, DiskVolumeInfo::used_pct),
            received_per_sec: network.received_per_sec,
            sent_per_sec: network.sent_per_sec,
            disk: sample.details.disk,
            gpu_pct: sample.hardware.gpu_pct.unwrap_or(0.0),
        }
    }
}

impl MeterPoint {
    fn level(&self, meter: Resource) -> f32 {
        match meter {
            Resource::Cpu => self.cpu_pct,
            Resource::Memory => self.memory_pct,
            Resource::Disk => self.disk_pct,
            Resource::Network => {
                self.received_per_sec.max(self.sent_per_sec) as f32 / (1 << 20) as f32
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MachineReadings {
    pub points: VecDeque<MeterPoint>,
    pub latest: Option<Arc<TelemetrySnapshot>>,
    pub error: Option<String>,
    pub every: Duration,
    pub failures: u32,
    pub settling: bool,
}

impl MachineReadings {
    fn shows(&self, meter: Resource, rule: MeterRule) -> bool {
        let Some(limit) = rule.above else {
            return true;
        };
        let since = self.points.back().map_or(0, |last| last.at_ms) - LINGER_MS;
        let mut recent = self.points.iter().filter(|point| point.at_ms > since);
        self.error.is_none() && recent.any(|point| point.level(meter) >= limit as f32)
    }

    fn receive(&mut self, reading: &Reading, detail: TelemetryDetail) -> Ask {
        let next = |every| Ask { every, detail };
        match &reading.outcome {
            Err(message) => {
                self.error = Some(message.clone());
                self.failures = (self.failures + 1).min(6);
                let wait = self.every * (1 << self.failures);
                next(wait.min(LONGEST_RETRY.max(self.every)))
            }
            Ok(_) if std::mem::take(&mut self.settling) => next(FIRST_PROCESS_SAMPLE),
            Ok(sample) => {
                self.error = None;
                self.failures = 0;
                if self.points.len() == MAX_POINTS {
                    self.points.pop_front();
                }
                self.points.push_back(sample.as_ref().into());
                self.latest = Some(Arc::clone(sample));
                next(self.every)
            }
        }
    }
}

#[derive(Default)]
struct Machines {
    readings: BTreeMap<HostId, MachineReadings>,
    detailed: Option<HostId>,
}

pub struct Feed {
    asker: Asker,
    machines: Arc<Mutex<Machines>>,
}

impl Feed {
    pub fn new(monitor: &Monitor, on_reading: impl Fn() + Send + Sync + 'static) -> Self {
        let machines = Arc::new(Mutex::new(Machines::default()));
        let shared = Arc::clone(&machines);
        let asker = monitor.asker(move |reading| {
            let next = {
                let machines = &mut *shared.lock();
                let detail = if machines.detailed.as_ref() == Some(&reading.host_id) {
                    TelemetryDetail::Full
                } else {
                    TelemetryDetail::Summary
                };
                let machine = machines.readings.get_mut(&reading.host_id)?;
                machine.receive(reading, detail)
            };
            on_reading();
            Some(next)
        });
        Self { asker, machines }
    }

    pub fn follow(&self, wanted: impl IntoIterator<Item = (HostId, Duration)>) {
        let wanted: BTreeMap<HostId, Duration> = wanted.into_iter().collect();
        let mut added = Vec::new();
        {
            let mut machines = self.machines.lock();
            machines.readings.retain(|id, _| wanted.contains_key(id));
            for (id, every) in wanted {
                let machine = machines.readings.entry(id.clone()).or_insert_with(|| {
                    added.push(id);
                    MachineReadings::default()
                });
                machine.every = every;
            }
        }
        for id in added {
            self.asker.ask(&id, Ask::now(TelemetryDetail::Summary));
        }
    }

    pub fn read_processes_of(&self, machine: Option<&HostId>) {
        {
            let mut machines = self.machines.lock();
            machines.detailed = machine.cloned();
            for (id, readings) in &mut machines.readings {
                readings.settling = Some(id) == machine;
            }
        }
        if let Some(id) = machine {
            self.asker.ask(id, Ask::now(TelemetryDetail::Full));
        }
    }

    pub fn of(&self, machine: &HostId) -> MachineReadings {
        let machines = self.machines.lock();
        machines.readings.get(machine).cloned().unwrap_or_default()
    }

    pub fn shows(&self, machine: &HostId, meter: Resource, rule: MeterRule) -> bool {
        let machines = self.machines.lock();
        let readings = machines.readings.get(machine);
        readings.map_or(rule.above.is_none(), |readings| readings.shows(meter, rule))
    }

    pub fn has_battery(&self, machine: &HostId) -> bool {
        let machines = self.machines.lock();
        let readings = machines.readings.get(machine);
        let sample = readings.and_then(|readings| readings.latest.as_ref());
        sample.is_some_and(|sample| sample.hardware.battery_pct.is_some())
    }

    pub fn latest(&self, machine: &HostId) -> Option<Arc<TelemetrySnapshot>> {
        let machines = self.machines.lock();
        let readings = machines.readings.get(machine)?;
        readings.latest.clone().filter(|_| readings.error.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(outcome: Result<TelemetrySnapshot, String>) -> Reading {
        Reading {
            host_id: HostId::ssh("demo"),
            detail: TelemetryDetail::Full,
            outcome: outcome.map(Arc::new),
            used_agent: true,
        }
    }

    fn machine() -> MachineReadings {
        MachineReadings {
            every: Duration::from_secs(5),
            ..Default::default()
        }
    }

    #[test]
    fn an_unreachable_machine_is_tried_less_often_until_it_answers() {
        let mut machine = machine();
        let mut waits = Vec::new();
        for _ in 0..8 {
            let ask = machine.receive(&reading(Err("offline".into())), TelemetryDetail::Summary);
            waits.push(ask.every.as_secs());
        }
        assert_eq!(waits, [10, 20, 40, 60, 60, 60, 60, 60]);
        assert_eq!(machine.error.as_deref(), Some("offline"));
        let answer = reading(Ok(TelemetrySnapshot::default()));
        let ask = machine.receive(&answer, TelemetryDetail::Summary);
        assert_eq!(ask.every, machine.every);
        assert!(machine.error.is_none());
    }

    #[test]
    fn the_first_process_reading_only_starts_the_measurement() {
        let mut machine = MachineReadings {
            settling: true,
            ..machine()
        };
        let answer = reading(Ok(TelemetrySnapshot::default()));
        let ask = machine.receive(&answer, TelemetryDetail::Full);
        assert_eq!(ask.every, FIRST_PROCESS_SAMPLE);
        assert!(machine.latest.is_none());
        let ask = machine.receive(&answer, TelemetryDetail::Full);
        assert_eq!(ask.every, machine.every);
        assert!(machine.latest.is_some());
    }

    #[test]
    fn a_limited_meter_shows_while_busy_and_lingers_after() {
        let mut machine = machine();
        let busy = MeterRule { above: Some(80) };
        let read = |machine: &mut MachineReadings, second: i64, pct: f32| {
            let mut sample = TelemetrySnapshot {
                timestamp_ms: second * 1000,
                ..Default::default()
            };
            sample.cpu.total_pct = pct;
            machine.receive(&reading(Ok(sample)), TelemetryDetail::Summary);
            machine.shows(Resource::Cpu, busy)
        };
        assert!(!machine.shows(Resource::Cpu, busy));
        assert!(machine.shows(Resource::Cpu, MeterRule::default()));
        assert!(!read(&mut machine, 100, 79.0));
        assert!(read(&mut machine, 105, 80.0));
        assert!(read(&mut machine, 134, 10.0));
        assert!(!read(&mut machine, 135, 10.0));
        assert!(read(&mut machine, 140, 95.0));
        machine.receive(&reading(Err("offline".into())), TelemetryDetail::Summary);
        assert!(!machine.shows(Resource::Cpu, busy));
    }

    #[test]
    fn network_limits_count_the_busier_direction() {
        let point = MeterPoint {
            received_per_sec: 2 << 20,
            sent_per_sec: 6 << 20,
            ..Default::default()
        };
        assert_eq!(point.level(Resource::Network), 6.0);
    }

    #[test]
    fn old_points_leave_the_chart() {
        let mut machine = machine();
        for _ in 0..MAX_POINTS + 5 {
            let answer = reading(Ok(TelemetrySnapshot::default()));
            machine.receive(&answer, TelemetryDetail::Summary);
        }
        assert_eq!(machine.points.len(), MAX_POINTS);
    }
}

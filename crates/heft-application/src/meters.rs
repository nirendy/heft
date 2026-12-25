use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use heft_core::HostId;
use heft_core::resources::{TelemetryDetail, TelemetrySnapshot};
use heft_scanner::LocalTelemetryCollector;
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

pub const METER_POINTS: usize = 90;
const FIRST_PROCESS_SAMPLE: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MeterPoint {
    pub cpu_pct: f32,
    pub memory_pct: f32,
    pub received_per_sec: u64,
    pub sent_per_sec: u64,
}

impl MeterPoint {
    fn of(sample: &TelemetrySnapshot) -> Self {
        let network = sample.network.unwrap_or_default();
        Self {
            cpu_pct: sample.cpu.total_pct,
            memory_pct: sample.memory.used_pct(),
            received_per_sec: network.received_per_sec,
            sent_per_sec: network.sent_per_sec,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MeterReadings {
    pub points: VecDeque<MeterPoint>,
    pub latest: Option<Arc<TelemetrySnapshot>>,
}

impl MeterReadings {
    fn push(&mut self, sample: TelemetrySnapshot) {
        if self.points.len() == METER_POINTS {
            self.points.pop_front();
        }
        self.points.push_back(MeterPoint::of(&sample));
        self.latest = Some(Arc::new(sample));
    }
}

enum Change {
    Interval(Duration),
    Detail(TelemetryDetail),
}

pub struct Meters {
    readings: Arc<Mutex<MeterReadings>>,
    changes: Sender<Change>,
}

impl Meters {
    pub fn start(interval: Duration, on_reading: impl Fn() + Send + 'static) -> Self {
        let readings = Arc::new(Mutex::new(MeterReadings::default()));
        let (changes, received) = unbounded();
        let shared = Arc::clone(&readings);
        std::thread::spawn(move || sample(&shared, &received, interval, on_reading));
        Self { readings, changes }
    }

    pub fn readings(&self) -> Arc<Mutex<MeterReadings>> {
        Arc::clone(&self.readings)
    }

    pub fn set_interval(&self, interval: Duration) {
        let _ = self.changes.send(Change::Interval(interval));
    }

    pub fn process_switch(&self) -> ProcessSwitch {
        ProcessSwitch(self.changes.clone())
    }
}

pub struct ProcessSwitch(Sender<Change>);

impl ProcessSwitch {
    pub fn set(&self, wanted: bool) {
        let detail = if wanted {
            TelemetryDetail::Full
        } else {
            TelemetryDetail::Summary
        };
        let _ = self.0.send(Change::Detail(detail));
    }
}

fn sample(
    readings: &Mutex<MeterReadings>,
    changes: &Receiver<Change>,
    mut interval: Duration,
    on_reading: impl Fn(),
) {
    let Ok(mut collector) = LocalTelemetryCollector::new() else {
        return;
    };
    let mut detail = TelemetryDetail::Summary;
    let mut wait = Duration::ZERO;
    loop {
        match changes.recv_timeout(wait) {
            Ok(Change::Interval(next)) => {
                interval = next;
                continue;
            }
            Ok(Change::Detail(next)) => {
                let opening = next == TelemetryDetail::Full && detail != next;
                detail = next;
                if opening {
                    let _ = collector.collect_with_detail(&HostId::LOCAL, "", detail);
                    wait = FIRST_PROCESS_SAMPLE;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Ok(reading) = collector.collect_with_detail(&HostId::LOCAL, "", detail) {
            readings.lock().push(reading);
            on_reading();
        }
        wait = interval;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::bounded;

    const SOON: Duration = Duration::from_secs(10);

    #[test]
    fn processes_are_read_only_while_wanted() {
        let (seen, reading) = bounded(1);
        let meters = Meters::start(Duration::from_millis(300), move || {
            let _ = seen.try_send(());
        });
        let readings = meters.readings();
        let processes = meters.process_switch();
        let next = |wanted: bool| {
            for _ in 0..20 {
                reading.recv_timeout(SOON).unwrap();
                let latest = readings.lock().latest.clone().unwrap();
                if latest.processes.is_empty() != wanted {
                    return latest;
                }
            }
            panic!()
        };
        assert!(next(false).memory.total_bytes > 0);
        processes.set(true);
        assert!(next(true).processes.iter().any(|p| p.cpu_pct > 0.0));
        processes.set(false);
        next(false);
        assert!(readings.lock().points.len() > 2);
    }

    #[test]
    fn sampling_stops_with_its_owner() {
        let (seen, reading) = unbounded();
        let meters = Meters::start(Duration::from_millis(50), move || {
            let _ = seen.send(());
        });
        reading.recv_timeout(SOON).unwrap();
        drop(meters);
        while reading.recv_timeout(SOON).is_ok() {}
        assert_eq!(
            reading.recv_timeout(SOON),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn old_points_leave_the_chart() {
        let sample = LocalTelemetryCollector::new()
            .and_then(|mut c| c.collect_with_detail(&HostId::LOCAL, "", TelemetryDetail::Summary))
            .unwrap();
        let mut readings = MeterReadings::default();
        for _ in 0..METER_POINTS + 5 {
            readings.push(sample.clone());
        }
        assert_eq!(readings.points.len(), METER_POINTS);
    }
}

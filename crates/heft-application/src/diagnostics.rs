use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
pub enum Operation {
    Scan,
    Audit,
    TreeRebuild,
    DesktopUi,
}

pub struct Timing {
    pub operation: Operation,
    pub samples: usize,
    pub median: Duration,
    pub p95: Duration,
}

pub fn timings() -> Vec<Timing> {
    let snapshot = HISTORY.lock().unwrap().clone();
    snapshot
        .into_iter()
        .map(|(operation, mut durations)| {
            let samples = durations.len();
            durations.make_contiguous().sort_unstable();
            Timing {
                operation,
                samples,
                median: (durations[(samples - 1) / 2] + durations[samples / 2]) / 2,
                p95: durations[(95 * samples).div_ceil(100) - 1],
            }
        })
        .collect()
}

impl Operation {
    pub fn start(self) -> Measurement {
        Measurement(self, Instant::now())
    }
}

#[must_use]
pub struct Measurement(Operation, Instant);

const CAPACITY: usize = 128;
static HISTORY: Mutex<BTreeMap<Operation, VecDeque<Duration>>> = Mutex::new(BTreeMap::new());

impl Drop for Measurement {
    fn drop(&mut self) {
        let elapsed = self.1.elapsed();
        let mut history = HISTORY.lock().unwrap();
        let recent = history.entry(self.0).or_default();
        if recent.len() == CAPACITY {
            recent.pop_front();
        }
        recent.push_back(elapsed);
    }
}

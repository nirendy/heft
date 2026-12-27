use crate::monitor::Reading;
use crate::store::{HOUR, Sample, StateStore};
use heft_core::HostId;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::Path;

const MINUTE: i64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeSpace {
    pub at_ms: i64,
    pub bytes: u64,
}

pub(crate) struct FreeSpaceLog(Mutex<Option<Open>>);

struct Open {
    store: StateStore,
    minutes: HashMap<HostId, i64>,
    tidied_hour: i64,
}

impl FreeSpaceLog {
    pub(crate) fn at(path: &Path) -> Self {
        let folder = path.parent().map(std::fs::create_dir_all);
        let store = folder
            .is_none_or(|made| made.is_ok())
            .then(|| StateStore::open(path).ok())
            .flatten();
        Self(Mutex::new(store.map(|store| Open {
            store,
            minutes: HashMap::new(),
            tidied_hour: 0,
        })))
    }

    pub(crate) fn note(&self, reading: &Reading) {
        let Ok(snapshot) = &reading.outcome else {
            return;
        };
        let sample = Sample::from(snapshot.as_ref());
        let mut log = self.0.lock();
        let Some(log) = log.as_mut().filter(|_| sample.root_free_bytes.is_some()) else {
            return;
        };
        let minute = sample.ts_ms.div_euclid(MINUTE);
        if log.minutes.insert(reading.host_id.clone(), minute) == Some(minute) {
            return;
        }
        let _ = log
            .store
            .record_telemetry(reading.host_id.as_str(), &sample);
        let hour = sample.ts_ms.div_euclid(HOUR);
        if hour > log.tidied_hour && log.store.rollup_and_prune(sample.ts_ms).is_ok() {
            log.tidied_hour = hour;
        }
    }

    pub(crate) fn since(&self, host_id: &HostId, since_ms: i64) -> Vec<FreeSpace> {
        let log = self.0.lock();
        let history = log
            .as_ref()
            .and_then(|log| log.store.query_history(host_id.as_str(), since_ms).ok())
            .unwrap_or_default();
        let raw: Vec<_> = history
            .raw
            .iter()
            .filter_map(|sample| point(sample.ts_ms, sample.root_free_bytes))
            .collect();
        let rolled = |buckets: &[crate::store::Rollup]| -> Vec<FreeSpace> {
            buckets
                .iter()
                .filter_map(|bucket| point(bucket.bucket_start_ms, bucket.root_free_min_bytes))
                .collect()
        };
        let mut points = raw;
        for coarser in [rolled(&history.hourly), rolled(&history.daily)] {
            let finer_from = points.first().map_or(i64::MAX, |first| first.at_ms);
            let older = coarser.into_iter().filter(|p| p.at_ms < finer_from);
            points = older.chain(points).collect();
        }
        points
    }
}

fn point(at_ms: i64, bytes: Option<u64>) -> Option<FreeSpace> {
    Some(FreeSpace {
        at_ms,
        bytes: bytes?,
    })
}

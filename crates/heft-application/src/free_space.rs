use crate::monitor::Reading;
use heft_core::HostId;
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

const MINUTE_MS: i64 = 60_000;
const HOUR: i64 = 60;
const REMEMBERED: i64 = 366 * 24 * HOUR;
const MOST_CLOSE_POINTS: i64 = 1_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeSpace {
    pub at_ms: i64,
    pub bytes: u64,
}

pub(crate) struct FreeSpaceLog(Mutex<Option<Open>>);

struct Open {
    store: Connection,
    noted: HashMap<HostId, i64>,
    pruned_hour: i64,
}

impl FreeSpaceLog {
    pub(crate) fn at(path: &Path) -> Self {
        let folder = path.parent().map(std::fs::create_dir_all);
        let store = folder
            .is_none_or(|made| made.is_ok())
            .then(|| open(path).ok())
            .flatten();
        Self(Mutex::new(store.map(|store| Open {
            store,
            noted: HashMap::new(),
            pruned_hour: 0,
        })))
    }

    pub(crate) fn note(&self, reading: &Reading) {
        let Ok(snapshot) = &reading.outcome else {
            return;
        };
        let volume = snapshot.volume_for_path("/");
        let Some(volume) = volume.filter(|volume| volume.total_bytes > 0) else {
            return;
        };
        let minute = snapshot.timestamp_ms.div_euclid(MINUTE_MS);
        let mut log = self.0.lock();
        let Some(log) = log.as_mut() else {
            return;
        };
        if log.noted.insert(reading.host_id.clone(), minute) == Some(minute) {
            return;
        }
        let _ = add(&log.store, &reading.host_id, minute, volume.available_bytes);
        let hour = minute.div_euclid(HOUR);
        if hour > log.pruned_hour && prune(&log.store, minute - REMEMBERED).is_ok() {
            log.pruned_hour = hour;
        }
    }

    pub(crate) fn read(&self, host_id: &HostId, close: Range<i64>) -> Vec<FreeSpace> {
        let log = self.0.lock();
        let points = log
            .as_ref()
            .and_then(|log| points(&log.store, host_id, close).ok());
        points.unwrap_or_default()
    }
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let store = Connection::open(path)?;
    store.execute_batch(
        "CREATE TABLE IF NOT EXISTS free_space_host(
            number INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE);
         CREATE TABLE IF NOT EXISTS free_space(
            host INTEGER NOT NULL, minute INTEGER NOT NULL, bytes INTEGER NOT NULL,
            PRIMARY KEY(host, minute)) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS free_space_hour(
            host INTEGER NOT NULL, hour INTEGER NOT NULL, least_bytes INTEGER NOT NULL,
            PRIMARY KEY(host, hour)) WITHOUT ROWID;",
    )?;
    Ok(store)
}

fn add(store: &Connection, host_id: &HostId, minute: i64, bytes: u64) -> rusqlite::Result<()> {
    let id = host_id.as_str();
    let store = store.unchecked_transaction()?;
    store.execute("INSERT OR IGNORE INTO free_space_host(id) VALUES(?)", [id])?;
    store.execute(
        "INSERT OR REPLACE INTO free_space
         SELECT number, ?2, ?3 FROM free_space_host WHERE id = ?1",
        params![id, minute, bytes],
    )?;
    store.execute(
        "INSERT INTO free_space_hour
         SELECT number, ?2, ?3 FROM free_space_host WHERE id = ?1
         ON CONFLICT DO UPDATE SET least_bytes = min(least_bytes, excluded.least_bytes)",
        params![id, minute.div_euclid(HOUR), bytes],
    )?;
    store.commit()
}

fn prune(store: &Connection, oldest: i64) -> rusqlite::Result<()> {
    store.execute("DELETE FROM free_space WHERE minute < ?", [oldest])?;
    let oldest_hour = oldest.div_euclid(HOUR);
    store.execute("DELETE FROM free_space_hour WHERE hour < ?", [oldest_hour])?;
    Ok(())
}

fn points(
    store: &Connection,
    host_id: &HostId,
    close: Range<i64>,
) -> rusqlite::Result<Vec<FreeSpace>> {
    let from = close.start.div_euclid(MINUTE_MS * HOUR) * HOUR;
    let to = (close.end.div_euclid(MINUTE_MS * HOUR) + 1) * HOUR;
    let step = (to - from) / MOST_CLOSE_POINTS + 1;
    let mut query = store.prepare_cached(
        "WITH chosen AS (SELECT number FROM free_space_host WHERE id = ?1)
         SELECT hour * ?5, least_bytes FROM free_space_hour
         WHERE host = (SELECT number FROM chosen)
           AND (?4 >= ?5 OR hour * ?5 < ?2 OR hour * ?5 >= ?3)
         UNION ALL
         SELECT min(minute), min(bytes) FROM free_space
         WHERE host = (SELECT number FROM chosen)
           AND ?4 < ?5 AND minute >= ?2 AND minute < ?3
         GROUP BY minute / ?4
         ORDER BY 1",
    )?;
    let rows = query.query_map(params![host_id.as_str(), from, to, step, HOUR], |row| {
        Ok(FreeSpace {
            at_ms: row.get::<_, i64>(0)? * MINUTE_MS,
            bytes: row.get(1)?,
        })
    })?;
    rows.collect()
}

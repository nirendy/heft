use crate::monitor::Reading;
use heft_core::HostId;
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

const MINUTE_MS: i64 = 60_000;
const HOUR: i64 = 60;
const RECENT: i64 = 30 * 24 * HOUR;
const FEW_MINUTES: u64 = 10_000;
const USUAL_BYTES_OF_MINUTE: f64 = 35.0;
const MOST_CLOSE_POINTS: i64 = 1_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeSpace {
    pub at_ms: i64,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct RecordedHost {
    pub host_id: HostId,
    pub minutes: u64,
    pub oldest_ms: i64,
    pub(crate) recent_share: f64,
}

impl RecordedHost {
    pub(crate) fn minutes_at(&self, at_ms: i64, now_ms: i64, longest_ms: Option<i64>) -> f64 {
        let longest = longest_ms.unwrap_or(i64::MAX);
        let recorded = (now_ms - self.oldest_ms).max(MINUTE_MS);
        let ahead = at_ms - now_ms;
        let remaining = longest.saturating_sub(ahead).clamp(0, recorded);
        let kept = self.minutes as f64 * remaining as f64 / recorded as f64;
        kept + self.recent_share * (ahead.min(longest) / MINUTE_MS) as f64
    }
}

#[derive(Debug, Clone, Default)]
pub struct FreeSpaceUse {
    pub bytes: u64,
    pub hosts: Vec<RecordedHost>,
}

impl FreeSpaceUse {
    pub(crate) fn bytes_of_minute(&self) -> f64 {
        let minutes: u64 = self.hosts.iter().map(|host| host.minutes).sum();
        if minutes < FEW_MINUTES {
            USUAL_BYTES_OF_MINUTE
        } else {
            self.bytes as f64 / minutes as f64
        }
    }
}

pub(crate) struct FreeSpaceLog(Mutex<Option<Open>>);

struct Open {
    store: Connection,
    noted: HashMap<HostId, i64>,
    longest: Option<i64>,
    pruned_hour: i64,
}

impl Open {
    fn at(path: &Path) -> Option<Self> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).ok()?;
        }
        Some(Self {
            store: open(path).ok()?,
            noted: HashMap::new(),
            longest: None,
            pruned_hour: 0,
        })
    }
}

impl FreeSpaceLog {
    pub(crate) fn at(path: &Path) -> Self {
        Self(Mutex::new(Open::at(path)))
    }

    pub(crate) fn move_to(&self, path: &Path) {
        *self.0.lock() = Open::at(path);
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
        if let Some(longest) = log.longest
            && hour > log.pruned_hour
            && prune(&log.store, minute - longest).is_ok()
        {
            log.pruned_hour = hour;
        }
    }

    pub(crate) fn keep_for(&self, longest_ms: Option<i64>, now_ms: i64) -> rusqlite::Result<()> {
        let mut log = self.0.lock();
        let Some(log) = log.as_mut() else {
            return Ok(());
        };
        log.longest = longest_ms.map(|longest| longest / MINUTE_MS);
        let Some(longest) = log.longest else {
            return Ok(());
        };
        let removed = prune(&log.store, now_ms / MINUTE_MS - longest)?;
        if removed as u64 >= FEW_MINUTES {
            log.store.execute_batch("VACUUM")?;
        }
        Ok(())
    }

    pub(crate) fn measure(&self, file: &Path, now_ms: i64) -> FreeSpaceUse {
        let log = self.0.lock();
        let hosts = log
            .as_ref()
            .and_then(|log| recorded_hosts(&log.store, now_ms / MINUTE_MS).ok());
        FreeSpaceUse {
            bytes: std::fs::metadata(file).map_or(0, |file| file.len()),
            hosts: hosts.unwrap_or_default(),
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

fn prune(store: &Connection, oldest: i64) -> rusqlite::Result<usize> {
    let removed = store.execute("DELETE FROM free_space WHERE minute < ?", [oldest])?;
    let oldest_hour = oldest.div_euclid(HOUR);
    store.execute("DELETE FROM free_space_hour WHERE hour < ?", [oldest_hour])?;
    Ok(removed)
}

fn recorded_hosts(store: &Connection, now: i64) -> rusqlite::Result<Vec<RecordedHost>> {
    let mut query = store.prepare(
        "SELECT id, count(*), min(minute), count(*) FILTER (WHERE minute > ?1)
         FROM free_space JOIN free_space_host ON number = host GROUP BY host",
    )?;
    let hosts = query.query_map([now - RECENT], |row| {
        let oldest: i64 = row.get(2)?;
        let recent: i64 = row.get(3)?;
        let sample = (now - oldest).clamp(24 * HOUR, RECENT);
        Ok(RecordedHost {
            host_id: HostId::from(row.get::<_, String>(0)?.as_str()),
            minutes: row.get(1)?,
            oldest_ms: oldest * MINUTE_MS,
            recent_share: (recent as f64 / sample as f64).min(1.0),
        })
    })?;
    hosts.collect()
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

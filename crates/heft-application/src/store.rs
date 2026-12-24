use crate::alerts::{AlertStateEntry, HostBaseline};
use anyhow::Result;
use heft_core::resources::TelemetrySnapshot;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub(crate) const HOUR: i64 = 3_600_000;
pub(crate) const DAY: i64 = 24 * HOUR;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Sample {
    pub ts_ms: i64,
    pub cpu_pct: f64,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub root_free_bytes: Option<u64>,
    pub root_total_bytes: Option<u64>,
    pub load_1m: f64,
}
impl From<&TelemetrySnapshot> for Sample {
    fn from(s: &TelemetrySnapshot) -> Self {
        let root = s.volume_for_path("/").filter(|v| v.total_bytes > 0);
        Self {
            ts_ms: s.timestamp_ms,
            cpu_pct: s.cpu.total_pct.into(),
            mem_used_bytes: s.memory.used_bytes,
            mem_total_bytes: s.memory.total_bytes,
            swap_used_bytes: s.memory.swap_used,
            swap_total_bytes: s.memory.swap_total,
            root_free_bytes: root.map(|v| v.available_bytes),
            root_total_bytes: root.map(|v| v.total_bytes),
            load_1m: s.cpu.load_avg[0],
        }
    }
}
impl Sample {
    pub(crate) fn used(&self) -> Option<u64> {
        Some(self.root_total_bytes?.saturating_sub(self.root_free_bytes?))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rollup {
    pub bucket_start_ms: i64,
    pub sample_count: u64,
    pub cpu_avg: f64,
    pub cpu_max: f64,
    pub mem_avg_bytes: f64,
    pub mem_max_bytes: u64,
    pub swap_max_bytes: u64,
    pub root_free_min_bytes: Option<u64>,
    pub root_used_max_bytes: Option<u64>,
}
/// Independent resolutions overlap. Use a single resolution per bucket.
#[derive(Debug, Serialize, Deserialize, Default)]
pub struct History {
    pub raw: Vec<Sample>,
    pub hourly: Vec<Rollup>,
    pub daily: Vec<Rollup>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ScanSummary {
    pub host_id: String,
    pub snapshot_id: String,
    pub ts_ms: i64,
    pub root_path: String,
    pub total_bytes: u64,
    pub allocated_bytes: u64,
    pub entry_count: u64,
    pub unclassified_bytes: u64,
    pub lens_totals_json: serde_json::Value,
}

pub struct StateStore(Connection);
impl StateStore {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }
    fn init(db: Connection) -> Result<Self> {
        db.execute_batch("
            CREATE TABLE IF NOT EXISTS telemetry_raw(
            host_id TEXT,ts_ms INTEGER,cpu_pct REAL,mem_used_bytes INTEGER,mem_total_bytes INTEGER,
            swap_used_bytes INTEGER,swap_total_bytes INTEGER,root_free_bytes INTEGER,root_total_bytes INTEGER,
            load_1m REAL,PRIMARY KEY(host_id,ts_ms));
            CREATE TABLE IF NOT EXISTS telemetry_rollup(
            host_id TEXT,bucket_start_ms INTEGER,bucket_kind TEXT,sample_count INTEGER,cpu_avg REAL,cpu_max REAL,
            mem_avg_bytes REAL,mem_max_bytes INTEGER,swap_max_bytes INTEGER,root_free_min_bytes INTEGER,
            root_used_max_bytes INTEGER,PRIMARY KEY(host_id,bucket_kind,bucket_start_ms));
            CREATE TABLE IF NOT EXISTS scan_summaries(
            host_id TEXT,snapshot_id TEXT,ts_ms INTEGER,root_path TEXT,total_bytes INTEGER,allocated_bytes INTEGER,
            entry_count INTEGER,unclassified_bytes INTEGER,lens_totals_json TEXT,PRIMARY KEY(host_id,snapshot_id));
            CREATE INDEX IF NOT EXISTS scan_time ON scan_summaries(host_id,ts_ms);
            CREATE TABLE IF NOT EXISTS alert_state(rule_key TEXT,host_id TEXT,active INTEGER,last_fired_ms INTEGER,
            last_value REAL,detail_json TEXT,PRIMARY KEY(host_id,rule_key));")?;
        Ok(Self(db))
    }
    pub fn record_telemetry(&self, id: &str, s: &Sample) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO telemetry_raw VALUES(?,?,?,?,?,?,?,?,?,?)",
            params![
                id,
                s.ts_ms,
                s.cpu_pct,
                s.mem_used_bytes,
                s.mem_total_bytes,
                s.swap_used_bytes,
                s.swap_total_bytes,
                s.root_free_bytes,
                s.root_total_bytes,
                s.load_1m
            ],
        )?;
        Ok(())
    }
    /// Finalize only closed UTC buckets. Never rebuild from partially expired input.
    pub fn rollup_and_prune(&mut self, now: i64) -> Result<()> {
        let tx = self.0.transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO telemetry_rollup
            SELECT host_id,ts_ms/?1*?1,'hour',count(*),avg(cpu_pct),max(cpu_pct),
            avg(mem_used_bytes),max(mem_used_bytes),max(swap_used_bytes),min(root_free_bytes),
            max(max(0,root_total_bytes-root_free_bytes))
            FROM telemetry_raw WHERE ts_ms < ?2 GROUP BY 1,2",
            [HOUR, now.div_euclid(HOUR) * HOUR],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO telemetry_rollup
            SELECT host_id,bucket_start_ms/?1*?1,'day',sum(sample_count),
            sum(cpu_avg*sample_count)/sum(sample_count),max(cpu_max),
            sum(mem_avg_bytes*sample_count)/sum(sample_count),max(mem_max_bytes),
            max(swap_max_bytes),min(root_free_min_bytes),max(root_used_max_bytes)
            FROM telemetry_rollup WHERE bucket_kind='hour' AND bucket_start_ms < ?2 GROUP BY 1,2",
            [DAY, now.div_euclid(DAY) * DAY],
        )?;
        tx.execute("DELETE FROM telemetry_raw WHERE ts_ms < ?", [now - 2 * DAY])?;
        for (kind, days) in [("hour", 30), ("day", 365)] {
            tx.execute(
                "DELETE FROM telemetry_rollup WHERE bucket_kind=? AND bucket_start_ms < ?",
                params![kind, now - days * DAY],
            )?;
        }
        tx.execute(
            "DELETE FROM scan_summaries WHERE ts_ms < ?",
            [now - 365 * DAY],
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn query_history(&self, id: &str, since: i64) -> Result<History> {
        let mut samples = self.0.prepare(
            "SELECT ts_ms,cpu_pct,mem_used_bytes,mem_total_bytes,swap_used_bytes,
                    swap_total_bytes,root_free_bytes,root_total_bytes,load_1m
             FROM telemetry_raw WHERE host_id=? AND ts_ms>=? ORDER BY ts_ms",
        )?;
        let raw = samples
            .query_map((id, since), |r| {
                Ok(Sample {
                    ts_ms: r.get(0)?,
                    cpu_pct: r.get(1)?,
                    mem_used_bytes: r.get(2)?,
                    mem_total_bytes: r.get(3)?,
                    swap_used_bytes: r.get(4)?,
                    swap_total_bytes: r.get(5)?,
                    root_free_bytes: r.get(6)?,
                    root_total_bytes: r.get(7)?,
                    load_1m: r.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut aggregates = self.0.prepare(
            "SELECT bucket_start_ms,sample_count,cpu_avg,cpu_max,mem_avg_bytes,
                    mem_max_bytes,swap_max_bytes,root_free_min_bytes,root_used_max_bytes
             FROM telemetry_rollup WHERE host_id=? AND bucket_kind=? AND bucket_start_ms>=?
             ORDER BY bucket_start_ms",
        )?;
        let mut buckets = |kind: &str| -> rusqlite::Result<Vec<Rollup>> {
            aggregates
                .query_map((id, kind, since), |r| {
                    Ok(Rollup {
                        bucket_start_ms: r.get(0)?,
                        sample_count: r.get(1)?,
                        cpu_avg: r.get(2)?,
                        cpu_max: r.get(3)?,
                        mem_avg_bytes: r.get(4)?,
                        mem_max_bytes: r.get(5)?,
                        swap_max_bytes: r.get(6)?,
                        root_free_min_bytes: r.get(7)?,
                        root_used_max_bytes: r.get(8)?,
                    })
                })?
                .collect()
        };
        Ok(History {
            raw,
            hourly: buckets("hour")?,
            daily: buckets("day")?,
        })
    }
    pub(crate) fn latest(&self, id: &str) -> Result<Option<Sample>> {
        let ts: Option<i64> = self.0.query_row(
            "SELECT max(ts_ms) FROM telemetry_raw WHERE host_id=?",
            [id],
            |r| r.get(0),
        )?;
        match ts {
            Some(t) => Ok(self.query_history(id, t)?.raw.pop()),
            None => Ok(None),
        }
    }
    /// Anchor offline analysis at the newest observation. Polling uses the hub clock.
    pub fn compute_baseline(&self, id: &str, window_ms: i64) -> Result<Option<HostBaseline>> {
        let end:Option<i64>=self.0.query_row(
            "SELECT coalesce(
              (SELECT max(ts_ms) FROM telemetry_raw WHERE host_id=?1),
              (SELECT max(bucket_start_ms+CASE bucket_kind WHEN 'day' THEN 86400000 ELSE 3600000 END-1)
               FROM telemetry_rollup WHERE host_id=?1))",[id],|r|r.get(0))?;
        match end {
            None => Ok(None),
            Some(t) => self.baseline_between(id, t - window_ms, t + 1),
        }
    }
    // Prefer the largest fully contained buckets, then fill gaps with finer data.
    pub(crate) fn baseline_between(
        &self,
        id: &str,
        start: i64,
        end: i64,
    ) -> Result<Option<HostBaseline>> {
        let mut q = self.0.prepare("
            WITH days AS (SELECT * FROM telemetry_rollup WHERE host_id=?1 AND bucket_kind='day' AND bucket_start_ms>=?2 AND bucket_start_ms+86400000<=?3),
            hours AS (SELECT * FROM telemetry_rollup WHERE host_id=?1 AND bucket_kind='hour' AND bucket_start_ms>=?2 AND bucket_start_ms+3600000<=?3
            AND bucket_start_ms/86400000*86400000 NOT IN (SELECT bucket_start_ms FROM days)),
            points(t,n,c,cm,m,mm,s,d) AS (
            SELECT bucket_start_ms,sample_count,cpu_avg,cpu_max,mem_avg_bytes,mem_max_bytes,swap_max_bytes,root_used_max_bytes FROM days
            UNION ALL SELECT bucket_start_ms,sample_count,cpu_avg,cpu_max,mem_avg_bytes,mem_max_bytes,swap_max_bytes,root_used_max_bytes FROM hours
            UNION ALL SELECT ts_ms,1,cpu_pct,cpu_pct,mem_used_bytes,mem_used_bytes,swap_used_bytes,max(0,root_total_bytes-root_free_bytes)
            FROM telemetry_raw WHERE host_id=?1 AND ts_ms>=?2 AND ts_ms<?3
            AND ts_ms/86400000*86400000 NOT IN (SELECT bucket_start_ms FROM days)
            AND ts_ms/3600000*3600000 NOT IN (SELECT bucket_start_ms FROM hours))
            SELECT sum(n),sum(c*n)/sum(n),max(cm),sum(1.0*m*n)/sum(n),max(mm),max(s),max(d) FROM points")?;
        Ok(q.query_row((id, start, end), |r| {
            let Some(sample_count) = r.get(0)? else {
                return Ok(None);
            };
            Ok(Some(HostBaseline {
                sample_count,
                cpu_avg: r.get(1)?,
                cpu_max: r.get(2)?,
                mem_avg_bytes: r.get(3)?,
                mem_max_bytes: r.get(4)?,
                swap_max_bytes: r.get(5)?,
                root_used_max_bytes: r.get(6)?,
            }))
        })?)
    }
    pub fn record_scan_summary(&self, s: &ScanSummary) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO scan_summaries VALUES(?,?,?,?,?,?,?,?,?)",
            params![
                s.host_id,
                s.snapshot_id,
                s.ts_ms,
                s.root_path,
                s.total_bytes,
                s.allocated_bytes,
                s.entry_count,
                s.unclassified_bytes,
                s.lens_totals_json.to_string()
            ],
        )?;
        Ok(())
    }
    pub fn query_scan_summaries(&self, id: &str, limit: usize) -> Result<Vec<ScanSummary>> {
        let mut q = self.0.prepare(
            "SELECT snapshot_id,ts_ms,root_path,total_bytes,allocated_bytes,entry_count,
                    unclassified_bytes,lens_totals_json
             FROM scan_summaries WHERE host_id=? ORDER BY ts_ms DESC,snapshot_id DESC LIMIT ?",
        )?;
        q.query_map((id, limit), |r| {
            Ok((
                ScanSummary {
                    host_id: id.into(),
                    snapshot_id: r.get(0)?,
                    ts_ms: r.get(1)?,
                    root_path: r.get(2)?,
                    total_bytes: r.get(3)?,
                    allocated_bytes: r.get(4)?,
                    entry_count: r.get(5)?,
                    unclassified_bytes: r.get(6)?,
                    ..Default::default()
                },
                r.get::<_, String>(7)?,
            ))
        })?
        .map(|row| {
            let (mut s, json) = row?;
            s.lens_totals_json = serde_json::from_str(&json)?;
            Ok(s)
        })
        .collect()
    }
    pub(crate) fn scan_pair(
        &self,
        id: &str,
        start: i64,
        split: i64,
        end: i64,
    ) -> Result<Option<(i64, i64)>> {
        use rusqlite::OptionalExtension;
        Ok(self
            .0
            .query_row(
                "WITH recent AS (
               SELECT root_path,unclassified_bytes FROM scan_summaries
               WHERE host_id=?1 AND ts_ms BETWEEN ?3 AND ?4
               ORDER BY ts_ms DESC,snapshot_id DESC LIMIT 1)
             SELECT old.unclassified_bytes,recent.unclassified_bytes
             FROM scan_summaries old JOIN recent USING(root_path)
             WHERE old.host_id=?1 AND old.ts_ms>=?2 AND old.ts_ms<?3
             ORDER BY old.ts_ms DESC,old.snapshot_id DESC LIMIT 1",
                (id, start, split, end),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }
    pub fn load_alert_state(&self, id: &str) -> Result<Vec<AlertStateEntry>> {
        let mut q = self.0.prepare(
            "SELECT rule_key,active,last_fired_ms,last_value,detail_json
             FROM alert_state WHERE host_id=? ORDER BY rule_key",
        )?;
        Ok(q.query_map([id], |r| {
            Ok(AlertStateEntry {
                host_id: id.into(),
                rule_key: r.get(0)?,
                active: r.get(1)?,
                last_fired_ms: r.get(2)?,
                last_value: r.get(3)?,
                detail_json: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
    }
    pub fn save_alert_state(&mut self, states: &[AlertStateEntry]) -> Result<()> {
        let tx = self.0.transaction()?;
        for s in states {
            tx.execute(
                "INSERT OR REPLACE INTO alert_state VALUES(?,?,?,?,?,?)",
                params![
                    s.rule_key,
                    s.host_id,
                    s.active,
                    s.last_fired_ms,
                    s.last_value,
                    s.detail_json
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

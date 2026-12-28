use crate::free_space::RecordedHost;
use crate::monitor::Reading;
use crate::patterns::{ActivityHistory, StretchUse, read_history, read_stretch};
use heft_core::resources::{ProcessInfo, ProcessTraffic, TelemetrySnapshot};
use heft_core::{HostId, Load, Resource};
use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags, Row, params};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) const MINUTE_MS: i64 = 60_000;
pub(crate) const HOUR: i64 = 60;
pub(crate) const DAY: i64 = 24 * HOUR;
pub(crate) const MINUTES_KEPT: i64 = 14 * DAY;
const LARGEST_OF_EACH: usize = 15;
const LATE_MINUTES: i64 = 5;
const MOST_POINTS: i64 = 1_500;
const FEW_PARTS: f64 = 500.0;
const USUAL_BYTES_OF_PART: f64 = 900.0;
const SMALLER_PROCESSES: &str = "";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    Minute,
    Hour,
}

impl Step {
    pub(crate) fn minutes(self) -> i64 {
        match self {
            Self::Minute => 1,
            Self::Hour => HOUR,
        }
    }

    pub(crate) fn finest_since(oldest: i64, now: i64) -> Self {
        if oldest >= now - MINUTES_KEPT {
            Self::Minute
        } else {
            Self::Hour
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Program {
    pub name: String,
    pub exe: Option<Arc<str>>,
    pub cwd: Option<Arc<str>>,
    pub serves_app: Option<Arc<str>>,
}

impl Program {
    fn of(process: &ProcessInfo) -> Self {
        Self {
            name: process.name.clone(),
            exe: process.exe.clone(),
            cwd: process.cwd.clone(),
            serves_app: process.serves_app.clone(),
        }
    }

    fn smaller_processes() -> Self {
        Self {
            name: SMALLER_PROCESSES.to_owned(),
            exe: None,
            cwd: None,
            serves_app: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityPoint {
    pub at_ms: i64,
    pub minutes: u64,
    pub average: Load,
    pub peak: Load,
}

pub(crate) fn as_processes(programs: Vec<(Program, Load)>) -> Vec<ProcessInfo> {
    let numbered = (1..).zip(programs);
    let process = |(number, (program, load)): (u32, (Program, Load))| ProcessInfo {
        pid: number,
        exe: program.exe,
        cwd: program.cwd,
        serves_app: program.serves_app,
        ..process_of(&program.name, load)
    };
    numbered.map(process).collect()
}

pub(crate) fn process_of(name: &str, load: Load) -> ProcessInfo {
    ProcessInfo {
        name: name.to_owned(),
        cpu_pct: load.of(Resource::Cpu) as f32 / 100.0,
        rss_bytes: load.of(Resource::Memory),
        network: Some(ProcessTraffic {
            received_per_sec: load.of(Resource::Network),
            sent_per_sec: 0,
        }),
        ..Default::default()
    }
}

#[derive(Default)]
struct Gathered {
    minute: i64,
    latest_ms: i64,
    readings: u64,
    total: Load,
    peak: Load,
    full_readings: u64,
    programs: HashMap<Program, Load>,
}

impl Gathered {
    fn add(&mut self, sample: &TelemetrySnapshot) {
        if self.latest_ms == sample.timestamp_ms {
            return;
        }
        self.latest_ms = sample.timestamp_ms;
        let load = Load::of_machine(sample);
        self.readings += 1;
        self.total = self.total.plus(load);
        self.peak = self.peak.or_higher(load);
        if sample.processes.is_empty() {
            return;
        }
        self.full_readings += 1;
        for process in &sample.processes {
            let sum = self.programs.entry(Program::of(process)).or_default();
            *sum = sum.plus(Load::of_process(process));
        }
    }

    fn save(&self, store: &Connection, host_id: &HostId) -> rusqlite::Result<()> {
        if self.readings == 0 {
            return Ok(());
        }
        let point = ActivityPoint {
            at_ms: self.minute * MINUTE_MS,
            minutes: 1,
            average: self.total.shared_by(self.readings),
            peak: self.peak,
        };
        let averages = self.programs.iter();
        let averages =
            averages.map(|(program, sum)| (program.clone(), sum.shared_by(self.full_readings)));
        save(store, host_id, Step::Minute, &point, &largest(averages))
    }
}

fn largest(programs: impl Iterator<Item = (Program, Load)>) -> Vec<(Program, Load)> {
    let mut programs: Vec<_> = programs.collect();
    let mut chosen = HashSet::new();
    for resource in Resource::OF_PROCESSES {
        let mut order: Vec<usize> = (0..programs.len()).collect();
        order.retain(|&index| programs[index].1.of(resource) > 0);
        order.sort_by_key(|&index| std::cmp::Reverse(programs[index].1.of(resource)));
        chosen.extend(order.into_iter().take(LARGEST_OF_EACH));
    }
    let mut rest = Load::default();
    let mut index = 0;
    programs.retain(|(program, load)| {
        let stays = chosen.contains(&index) && program.name != SMALLER_PROCESSES;
        index += 1;
        if !stays {
            rest = rest.plus(*load);
        }
        stays
    });
    if rest != Load::default() {
        programs.push((Program::smaller_processes(), rest));
    }
    programs
}

#[derive(Debug, Clone)]
pub(crate) struct ActivityHost {
    minutes: RecordedHost,
    hours: RecordedHost,
}

#[derive(Debug, Clone, Default)]
pub struct ActivityUse {
    pub bytes: u64,
    pub(crate) hosts: Vec<ActivityHost>,
}

impl ActivityHost {
    pub(crate) fn host_id(&self) -> &HostId {
        &self.minutes.host_id
    }

    pub(crate) fn parts_now(&self) -> f64 {
        (self.minutes.minutes + self.hours.minutes) as f64
    }

    pub(crate) fn parts_at(&self, at_ms: i64, now_ms: i64, longest_ms: Option<i64>) -> f64 {
        let shortest = Some(MINUTES_KEPT * MINUTE_MS);
        self.minutes.minutes_at(at_ms, now_ms, shortest)
            + self.hours.minutes_at(at_ms, now_ms, longest_ms)
    }
}

impl ActivityUse {
    pub fn oldest_ms(&self) -> Option<i64> {
        self.hosts.iter().map(|host| host.hours.oldest_ms).min()
    }

    pub(crate) fn bytes_of_part(&self) -> f64 {
        let parts: f64 = self.hosts.iter().map(ActivityHost::parts_now).sum();
        if parts < FEW_PARTS {
            USUAL_BYTES_OF_PART
        } else {
            self.bytes as f64 / parts
        }
    }
}

struct Open {
    path: PathBuf,
    store: Connection,
    gathered: HashMap<HostId, Gathered>,
    hours_kept: Option<i64>,
    rolled_up_to: HashMap<HostId, i64>,
}

pub(crate) struct ActivityLog(Mutex<Option<Open>>);

impl Open {
    fn at(path: &Path) -> Option<Self> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).ok()?;
        }
        Some(Self {
            path: path.to_owned(),
            store: open(path).ok()?,
            gathered: HashMap::new(),
            hours_kept: None,
            rolled_up_to: HashMap::new(),
        })
    }

    fn note(&mut self, host_id: &HostId, sample: &TelemetrySnapshot) -> rusqlite::Result<()> {
        let minute = sample.timestamp_ms.div_euclid(MINUTE_MS);
        let gathered = self.gathered.entry(host_id.clone()).or_default();
        let finished = (gathered.minute != minute).then(|| {
            let started = Gathered {
                minute,
                ..Gathered::default()
            };
            std::mem::replace(gathered, started)
        });
        gathered.add(sample);
        if let Some(finished) = finished {
            finished.save(&self.store, host_id)?;
        }
        let complete = (minute - LATE_MINUTES).div_euclid(HOUR) * HOUR;
        if self.rolled_up_to.get(host_id) != Some(&complete) {
            roll_up(&self.store, host_id, complete)?;
            prune(
                &self.store,
                Step::Minute,
                minute - MINUTES_KEPT,
                Some(host_id),
            )?;
            if let Some(longest) = self.hours_kept {
                prune(&self.store, Step::Hour, minute - longest, Some(host_id))?;
            }
            self.rolled_up_to.insert(host_id.clone(), complete);
        }
        Ok(())
    }
}

impl ActivityLog {
    pub(crate) fn at(path: &Path) -> Self {
        Self(Mutex::new(Open::at(path)))
    }

    pub(crate) fn move_to(&self, path: &Path) {
        *self.0.lock() = Open::at(path);
    }

    pub(crate) fn note(&self, reading: &Reading) {
        if let (Ok(sample), Some(log)) = (&reading.outcome, self.0.lock().as_mut()) {
            let _ = log.note(&reading.host_id, sample);
        }
    }

    pub(crate) fn keep_for(&self, longest_ms: Option<i64>, now_ms: i64) -> rusqlite::Result<()> {
        let mut log = self.0.lock();
        let Some(log) = log.as_mut() else {
            return Ok(());
        };
        log.hours_kept = longest_ms.map(|longest| longest / MINUTE_MS);
        let now = now_ms / MINUTE_MS;
        let mut removed = prune(&log.store, Step::Minute, now - MINUTES_KEPT, None)?;
        if let Some(longest) = log.hours_kept {
            removed += prune(&log.store, Step::Hour, now - longest, None)?;
        }
        log.store.execute(
            "DELETE FROM program WHERE number NOT IN (SELECT program FROM used)",
            [],
        )?;
        if removed > 0 {
            log.store.execute_batch("VACUUM")?;
        }
        Ok(())
    }

    pub(crate) fn history(
        &self,
        host_id: &HostId,
        shown: Range<i64>,
        now_ms: i64,
    ) -> ActivityHistory {
        self.read(|store| read_history(store, host_id, shown, now_ms))
    }

    pub(crate) fn stretch(&self, host_id: &HostId, during: &Range<i64>, now_ms: i64) -> StretchUse {
        if let Some(log) = self.0.lock().as_ref()
            && let Some(gathered) = log.gathered.get(host_id)
        {
            let _ = gathered.save(&log.store, host_id);
        }
        let now = now_ms.div_euclid(MINUTE_MS);
        self.read(|store| read_stretch(store, host_id, during, now))
    }

    pub(crate) fn measure(&self, now_ms: i64) -> ActivityUse {
        let path = self.0.lock().as_ref().map(|log| log.path.clone());
        let file = path.and_then(|path| std::fs::metadata(path).ok());
        ActivityUse {
            bytes: file.map_or(0, |file| file.len()),
            hosts: self.read(|store| recorded_hosts(store, now_ms.div_euclid(MINUTE_MS))),
        }
    }

    fn read<T: Default>(&self, read: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> T {
        let path = self.0.lock().as_ref().map(|log| log.path.clone());
        let store = path.and_then(|path| {
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()
        });
        let found = store.and_then(|store| read(&store).ok());
        found.unwrap_or_default()
    }
}

fn open(path: &Path) -> rusqlite::Result<Connection> {
    let mut store = Connection::open(path)?;
    let change = store.transaction()?;
    let lacks_apps = lacks_served_apps(&change)?;
    if lacks_apps {
        change.execute_batch("ALTER TABLE program RENAME TO program_without_apps")?;
    }
    create_tables(&change)?;
    if lacks_apps {
        change.execute_batch(
            "INSERT INTO program(number, name, exe, cwd, serves_app)
                SELECT number, name, exe, cwd, '' FROM program_without_apps;
             DROP TABLE program_without_apps;",
        )?;
    }
    change.commit()?;
    Ok(store)
}

fn lacks_served_apps(store: &Connection) -> rusqlite::Result<bool> {
    store.query_row(
        "SELECT count(*) > 0 AND sum(name = 'serves_app') = 0 FROM pragma_table_info('program')",
        [],
        |row| row.get(0),
    )
}

pub(crate) fn create_tables(store: &Connection) -> rusqlite::Result<()> {
    store.execute_batch(
        "CREATE TABLE IF NOT EXISTS host(number INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE);
         CREATE TABLE IF NOT EXISTS program(
            number INTEGER PRIMARY KEY, name TEXT NOT NULL, exe TEXT NOT NULL, cwd TEXT NOT NULL,
            serves_app TEXT NOT NULL, UNIQUE(name, exe, cwd, serves_app));
         CREATE TABLE IF NOT EXISTS total(
            step INTEGER NOT NULL, host INTEGER NOT NULL, start INTEGER NOT NULL,
            minutes INTEGER NOT NULL,
            cpu INTEGER NOT NULL, memory INTEGER NOT NULL, network INTEGER NOT NULL,
            cpu_peak INTEGER NOT NULL, memory_peak INTEGER NOT NULL, network_peak INTEGER NOT NULL,
            PRIMARY KEY(step, host, start)) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS used(
            step INTEGER NOT NULL, host INTEGER NOT NULL, start INTEGER NOT NULL,
            program INTEGER NOT NULL,
            cpu INTEGER NOT NULL, memory INTEGER NOT NULL, network INTEGER NOT NULL,
            PRIMARY KEY(step, host, start, program)) WITHOUT ROWID;",
    )
}

fn recorded_hosts(store: &Connection, now: i64) -> rusqlite::Result<Vec<ActivityHost>> {
    let mut query = store.prepare(
        "SELECT id,
            count(*) FILTER (WHERE step = 1), min(start) FILTER (WHERE step = 1),
            count(*) FILTER (WHERE step = 60), min(start)
         FROM total JOIN host ON number = host GROUP BY host",
    )?;
    let hosts = query.query_map([], |row| {
        let host_id = HostId::from(row.get::<_, String>(0)?.as_str());
        let count: u64 = row.get(1)?;
        let oldest = row.get::<_, Option<i64>>(2)?.unwrap_or(now);
        let sample = (now - oldest).clamp(DAY, MINUTES_KEPT);
        let recent_share = (count as f64 / sample as f64).min(1.0);
        Ok(ActivityHost {
            hours: RecordedHost {
                host_id: host_id.clone(),
                minutes: row.get(3)?,
                oldest_ms: row.get::<_, i64>(4)? * MINUTE_MS,
                recent_share: recent_share / HOUR as f64,
            },
            minutes: RecordedHost {
                host_id,
                minutes: count,
                oldest_ms: oldest * MINUTE_MS,
                recent_share,
            },
        })
    })?;
    hosts.collect()
}

fn load_at(row: &Row<'_>, first: usize) -> rusqlite::Result<Load> {
    let amount = |column| {
        row.get::<_, f64>(first + column)
            .map(|amount| amount as u64)
    };
    Ok(Load([amount(0)?, amount(1)?, amount(2)?]))
}

pub(crate) fn save(
    store: &Connection,
    host_id: &HostId,
    step: Step,
    point: &ActivityPoint,
    programs: &[(Program, Load)],
) -> rusqlite::Result<()> {
    let store = store.unchecked_transaction()?;
    let host = host_number(&store, host_id)?;
    let start = point.at_ms.div_euclid(MINUTE_MS);
    let Load([cpu, memory, network]) = point.average;
    let Load([cpu_peak, memory_peak, network_peak]) = point.peak;
    store.execute(
        "DELETE FROM used WHERE step = ? AND host = ? AND start = ?",
        [step.minutes(), host, start],
    )?;
    store
        .prepare_cached("INSERT OR REPLACE INTO total VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")?
        .execute(params![
            step.minutes(),
            host,
            start,
            point.minutes,
            cpu,
            memory,
            network,
            cpu_peak,
            memory_peak,
            network_peak,
        ])?;
    for (program, Load([cpu, memory, network])) in programs {
        let text = |field: &Option<Arc<str>>| field.as_deref().unwrap_or_default().to_owned();
        let (exe, cwd) = (text(&program.exe), text(&program.cwd));
        let serves_app = text(&program.serves_app);
        store
            .prepare_cached(
                "INSERT OR IGNORE INTO program(name, exe, cwd, serves_app) VALUES(?, ?, ?, ?)",
            )?
            .execute(params![program.name, exe, cwd, serves_app])?;
        store
            .prepare_cached(
                "INSERT OR REPLACE INTO used SELECT ?5, ?6, ?7, number, ?8, ?9, ?10
                 FROM program
                 WHERE name = ?1 AND exe = ?2 AND cwd = ?3 AND serves_app = ?4",
            )?
            .execute(params![
                program.name,
                exe,
                cwd,
                serves_app,
                step.minutes(),
                host,
                start,
                cpu,
                memory,
                network,
            ])?;
    }
    store.commit()
}

fn host_number(store: &Connection, host_id: &HostId) -> rusqlite::Result<i64> {
    let id = host_id.as_str();
    store
        .prepare_cached("INSERT OR IGNORE INTO host(id) VALUES(?)")?
        .execute([id])?;
    store
        .prepare_cached("SELECT number FROM host WHERE id = ?")?
        .query_row([id], |row| row.get(0))
}

fn prune(
    store: &Connection,
    step: Step,
    oldest: i64,
    of_host: Option<&HostId>,
) -> rusqlite::Result<usize> {
    let mut removed = 0;
    for table in ["total", "used"] {
        let delete = format!(
            "DELETE FROM {table} WHERE step = ?1 AND start < ?2
             AND host IN (SELECT number FROM host WHERE ?3 IS NULL OR id = ?3)"
        );
        let of_host = of_host.map(HostId::as_str);
        removed += store.execute(&delete, params![step.minutes(), oldest, of_host])?;
    }
    Ok(removed)
}

fn roll_up(store: &Connection, host_id: &HostId, complete: i64) -> rusqlite::Result<()> {
    let mut hours = store.prepare_cached(
        "SELECT DISTINCT start / 60 * 60 FROM total
         WHERE step = 1 AND host = (SELECT number FROM host WHERE id = ?1) AND start < ?2
           AND start >= (SELECT coalesce(max(start) + 60, 0) FROM total
                         WHERE step = 60 AND host = (SELECT number FROM host WHERE id = ?1))",
    )?;
    let hours: Vec<i64> = hours
        .query_map(params![host_id.as_str(), complete], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for hour in hours {
        let during = hour..hour + HOUR;
        let programs = usage(store, host_id, Step::Minute, std::slice::from_ref(&during))?;
        for point in points(store, host_id, Step::Minute, during, HOUR)? {
            let point = ActivityPoint {
                at_ms: hour * MINUTE_MS,
                ..point
            };
            let programs = largest(programs.iter().cloned());
            save(store, host_id, Step::Hour, &point, &programs)?;
        }
    }
    Ok(())
}

pub(crate) fn shown_points(
    store: &Connection,
    host_id: &HostId,
    during: Range<i64>,
    now: i64,
) -> rusqlite::Result<Vec<ActivityPoint>> {
    let step = Step::finest_since(during.start, now);
    let every = ((during.end - during.start) / MOST_POINTS + 1).max(step.minutes());
    points(store, host_id, step, during, every)
}

pub(crate) fn points(
    store: &Connection,
    host_id: &HostId,
    step: Step,
    during: Range<i64>,
    every: i64,
) -> rusqlite::Result<Vec<ActivityPoint>> {
    let mut query = store.prepare_cached(
        "SELECT min(start), sum(minutes),
            sum(1.0 * cpu * minutes) / sum(minutes),
            sum(1.0 * memory * minutes) / sum(minutes),
            sum(1.0 * network * minutes) / sum(minutes),
            1.0 * max(cpu_peak), 1.0 * max(memory_peak), 1.0 * max(network_peak)
         FROM total
         WHERE step = ? AND host = (SELECT number FROM host WHERE id = ?)
           AND start >= ? AND start < ?
         GROUP BY start / ? ORDER BY 1",
    )?;
    let asked = params![
        step.minutes(),
        host_id.as_str(),
        during.start,
        during.end,
        every
    ];
    let points = query.query_map(asked, |row| {
        Ok(ActivityPoint {
            at_ms: row.get::<_, i64>(0)? * MINUTE_MS,
            minutes: row.get(1)?,
            average: load_at(row, 2)?,
            peak: load_at(row, 5)?,
        })
    })?;
    points.collect()
}

pub(crate) fn usage(
    store: &Connection,
    host_id: &HostId,
    step: Step,
    windows: &[Range<i64>],
) -> rusqlite::Result<Vec<(Program, Load)>> {
    let mut minutes = 0;
    let mut sums: BTreeMap<(String, String, String), (String, Load)> = BTreeMap::new();
    let mut counted = store.prepare_cached(
        "SELECT coalesce(sum(minutes), 0) FROM total
         WHERE step = ? AND host = (SELECT number FROM host WHERE id = ?)
           AND start >= ? AND start < ?
           AND EXISTS (SELECT 1 FROM used WHERE used.step = total.step
                       AND used.host = total.host AND used.start = total.start)",
    )?;
    let mut added = store.prepare_cached(
        "SELECT name, cwd, serves_app, max(exe),
            sum(1.0 * used.cpu * minutes),
            sum(1.0 * used.memory * minutes),
            sum(1.0 * used.network * minutes)
         FROM used JOIN total USING(step, host, start) JOIN program ON number = program
         WHERE step = ? AND host = (SELECT number FROM host WHERE id = ?)
           AND start >= ? AND start < ?
         GROUP BY name, cwd, serves_app",
    )?;
    for window in windows {
        let asked = params![step.minutes(), host_id.as_str(), window.start, window.end];
        minutes += counted.query_row(asked, |row| row.get::<_, u64>(0))?;
        let mut rows = added.query(asked)?;
        while let Some(row) = rows.next()? {
            let program = (row.get(0)?, row.get(1)?, row.get(2)?);
            let sum = sums.entry(program).or_default();
            sum.0 = row.get(3)?;
            sum.1 = sum.1.plus(load_at(row, 4)?);
        }
    }
    let known = |text: String| (!text.is_empty()).then(|| text.into());
    let programs = sums
        .into_iter()
        .map(|((name, cwd, serves_app), (exe, sum))| {
            let program = Program {
                name,
                exe: known(exe),
                cwd: known(cwd),
                serves_app: known(serves_app),
            };
            (program, sum.shared_by(minutes))
        });
    Ok(programs.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fast_clock_on_one_host_keeps_the_hours_of_another() {
        let folder = tempfile::tempdir().unwrap();
        let mut log = Open::at(&folder.path().join("activity.db")).unwrap();
        let (right, fast) = (HostId::from("right"), HostId::from("fast"));
        let sample = |minute: i64| TelemetrySnapshot {
            timestamp_ms: minute * MINUTE_MS,
            ..Default::default()
        };
        for minute in (100 * HOUR..105 * HOUR + 40).step_by(20) {
            log.note(&fast, &sample(minute + 65)).unwrap();
            log.note(&right, &sample(minute)).unwrap();
        }
        let during = 100 * HOUR..105 * HOUR;
        let hours = points(&log.store, &right, Step::Hour, during, HOUR).unwrap();
        let minutes: Vec<u64> = hours.iter().map(|hour| hour.minutes).collect();
        assert_eq!(minutes, [3; 5]);
    }

    #[test]
    fn a_recorded_web_view_still_counts_toward_its_app() {
        let folder = tempfile::tempdir().unwrap();
        let mut log = Open::at(&folder.path().join("activity.db")).unwrap();
        let web_view = |app: &str| ProcessInfo {
            serves_app: Some(app.into()),
            ..process_of("WebContent", Load([100; 3]))
        };
        let host = HostId::from("mac");
        for minute in 1..3 {
            let sample = TelemetrySnapshot {
                timestamp_ms: minute * MINUTE_MS,
                processes: vec![web_view("Browser"), web_view("Mail")],
                ..Default::default()
            };
            log.note(&host, &sample).unwrap();
        }
        let used = usage(
            &log.store,
            &host,
            Step::Minute,
            std::slice::from_ref(&(1..2)),
        )
        .unwrap();
        let used = as_processes(used);
        let apps: Vec<&str> = used.iter().map(ProcessInfo::app_name).collect();
        assert_eq!(apps, ["Browser", "Mail"]);
    }

    #[test]
    fn a_history_from_before_web_views_had_apps_is_kept_and_continued() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("activity.db");
        let host = HostId::from("mac");
        let record = |log: &mut Open, minutes: Range<i64>| {
            for minute in minutes {
                let sample = TelemetrySnapshot {
                    timestamp_ms: minute * MINUTE_MS,
                    processes: vec![process_of("Browser", Load([100; 3]))],
                    ..Default::default()
                };
                log.note(&host, &sample).unwrap();
            }
        };
        let mut log = Open::at(&path).unwrap();
        record(&mut log, 1..3);
        log.store
            .execute_batch(
                "CREATE TABLE older(
                    number INTEGER PRIMARY KEY, name TEXT NOT NULL, exe TEXT NOT NULL,
                    cwd TEXT NOT NULL, UNIQUE(name, exe, cwd));
                 INSERT INTO older SELECT number, name, exe, cwd FROM program;
                 DROP TABLE program;
                 ALTER TABLE older RENAME TO program;",
            )
            .unwrap();

        let mut log = Open::at(&path).unwrap();
        record(&mut log, 3..5);
        for minute in [1, 3] {
            let during = minute..minute + 1;
            let used = usage(
                &log.store,
                &host,
                Step::Minute,
                std::slice::from_ref(&during),
            );
            assert_eq!(used.unwrap()[0].0.name, "Browser");
        }
    }
}

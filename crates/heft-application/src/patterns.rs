use crate::activity::{
    ActivityPoint, DAY, HOUR, MINUTE_MS, MINUTES_KEPT, Step, points, process_of, shown_points,
    usage,
};
use chrono::{DateTime, Datelike, Local, TimeZone, Timelike};
use heft_core::resources::ProcessInfo;
use heft_core::{HostId, Load, Resource};
use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

const BUCKET: i64 = 5;
const SMOOTHED_MINUTES: u64 = 15;
const LEAST_SMOOTHED_MINUTES: u64 = 8;
const LEAST_DAYS: usize = 3;
const LONGEST_PAUSE: i64 = 30;
const SHORTEST_STRETCH: i64 = 10;
const EXPLAINED_STRETCHES: usize = 5;
const RECENT_DAYS: i64 = 7;
const EARLIER_DAYS: i64 = 28;
const LEAST_EARLIER_DAYS: usize = 7;
const LEAST_MINUTES_OF_DAY: u64 = 120;
const MOST_DRIFTS: usize = 3;
const MIB: u64 = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsualHour {
    pub at_ms: i64,
    pub low: Load,
    pub high: Load,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppChange {
    pub name: String,
    pub now: u64,
    pub usual: u64,
}

impl AppChange {
    fn growth(&self) -> u64 {
        self.now.saturating_sub(self.usual)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnusualStretch {
    pub resource: Resource,
    pub during: Range<i64>,
    pub average: u64,
    pub usual_high: u64,
    pub app: Option<AppChange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drift {
    pub resource: Resource,
    pub app: Option<String>,
    pub during: Range<i64>,
    pub now: u64,
    pub before: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Patterns {
    pub usual: Vec<UsualHour>,
    pub unusual: Vec<UnusualStretch>,
    pub drifts: Vec<Drift>,
    pub days: usize,
}

impl Patterns {
    pub const LEAST_DAYS: usize = LEAST_DAYS + 1;
}

#[derive(Debug, Clone, Default)]
pub struct ActivityHistory {
    pub points: Vec<ActivityPoint>,
    pub patterns: Patterns,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparedWith {
    SameTimeOnOtherDays,
    TimeBefore,
}

#[derive(Debug, Clone)]
pub struct UsualUse {
    pub compared_with: ComparedWith,
    pub total: Load,
    pub processes: Vec<ProcessInfo>,
}

#[derive(Debug, Clone, Default)]
pub struct StretchUse {
    pub total: Load,
    pub processes: Vec<ProcessInfo>,
    pub usual: Option<UsualUse>,
}

impl StretchUse {
    pub fn is_recorded(&self) -> bool {
        self.total != Load::default()
    }

    pub fn largest_app(&self, resource: Resource) -> Option<AppChange> {
        app_changes(&self.processes, &[], resource)
            .into_iter()
            .next()
    }

    pub fn largest_growth(&self, resource: Resource) -> Option<AppChange> {
        let usual = &self.usual.as_ref()?.processes;
        let changes = app_changes(&self.processes, usual, resource);
        changes.into_iter().next()
    }
}

fn local(at_ms: i64) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(at_ms).single()
}

#[derive(Default)]
struct Usual(BTreeMap<i32, Vec<(u32, Load)>>);

impl Usual {
    fn learn(points: &[ActivityPoint]) -> Self {
        let mut days: BTreeMap<i32, Vec<(u32, Load)>> = BTreeMap::new();
        for point in points {
            if let Some(time) = local(point.at_ms) {
                let day = days.entry(time.num_days_from_ce()).or_default();
                day.push((time.hour(), point.average));
            }
        }
        Self(days)
    }

    fn at(&self, at_ms: i64) -> Option<UsualHour> {
        let time = local(at_ms)?;
        let near = time.hour().saturating_sub(1)..=time.hour() + 1;
        let other_days = self.0.iter();
        let other_days = other_days.filter(|(day, _)| **day != time.num_days_from_ce());
        let mut days = 0;
        let mut loads = Vec::new();
        for (_, day) in other_days {
            let before = loads.len();
            let then = day.iter().filter(|(hour, _)| near.contains(hour));
            loads.extend(then.map(|(_, load)| *load));
            days += usize::from(loads.len() > before);
        }
        if days < LEAST_DAYS {
            return None;
        }
        let share = |tenths: usize| {
            Load::from_each(|resource| {
                let mut amounts: Vec<u64> = loads.iter().map(|load| load.of(resource)).collect();
                amounts.sort_unstable();
                amounts[(amounts.len() - 1) * tenths / 10]
            })
        };
        Some(UsualHour {
            at_ms,
            low: share(1),
            high: share(9),
        })
    }
}

fn smoothed(points: &[ActivityPoint]) -> Vec<ActivityPoint> {
    let reach = (SMOOTHED_MINUTES as i64 / 2) * MINUTE_MS;
    let mut first = 0;
    let mut smoothed = Vec::with_capacity(points.len());
    for point in points {
        while points[first].at_ms < point.at_ms - reach {
            first += 1;
        }
        let near = points[first..].iter();
        let near = near.take_while(|other| other.at_ms <= point.at_ms + reach);
        let (minutes, sum) = near.fold((0, Load::default()), |(minutes, sum), other| {
            let weighted = other.average.times(other.minutes);
            (minutes + other.minutes, sum.plus(weighted))
        });
        if minutes >= LEAST_SMOOTHED_MINUTES {
            smoothed.push(ActivityPoint {
                minutes,
                average: sum.shared_by(minutes),
                ..*point
            });
        }
    }
    smoothed
}

fn limit_above(usual_high: u64, resource: Resource) -> u64 {
    match resource {
        Resource::Cpu => usual_high + 1_000,
        Resource::Network => usual_high * 3 + MIB,
        Resource::Memory | Resource::Disk => usual_high + usual_high / 10,
    }
}

fn unusual_stretches(
    points: &[ActivityPoint],
    usual: &HashMap<i64, UsualHour>,
    resource: Resource,
) -> Vec<UnusualStretch> {
    let mut stretches: Vec<(UnusualStretch, u64)> = Vec::new();
    for point in points {
        let Some(usual) = usual.get(&hour_of(point.at_ms)) else {
            continue;
        };
        let usual_high = usual.high.of(resource);
        let amount = point.average.of(resource);
        if amount <= limit_above(usual_high, resource) {
            continue;
        }
        let end = point.at_ms + BUCKET * MINUTE_MS;
        match stretches.last_mut() {
            Some((last, count)) if point.at_ms - last.during.end <= LONGEST_PAUSE * MINUTE_MS => {
                last.during.end = end;
                last.average += amount;
                last.usual_high = last.usual_high.max(usual_high);
                *count += 1;
            }
            _ => stretches.push((
                UnusualStretch {
                    resource,
                    during: point.at_ms..end,
                    average: amount,
                    usual_high,
                    app: None,
                },
                1,
            )),
        }
    }
    let average = |(stretch, count): (UnusualStretch, u64)| UnusualStretch {
        average: stretch.average / count,
        ..stretch
    };
    let is_long = |stretch: &UnusualStretch| {
        stretch.during.end - stretch.during.start >= SHORTEST_STRETCH * MINUTE_MS
    };
    stretches.into_iter().map(average).filter(is_long).collect()
}

fn hour_of(at_ms: i64) -> i64 {
    at_ms.div_euclid(HOUR * MINUTE_MS)
}

fn by_app(processes: &[ProcessInfo], resource: Resource) -> HashMap<&str, u64> {
    let mut apps = HashMap::new();
    for process in processes {
        *apps.entry(process.app_name()).or_default() += resource.used_by(process);
    }
    apps
}

fn app_changes(now: &[ProcessInfo], usual: &[ProcessInfo], resource: Resource) -> Vec<AppChange> {
    let usual = by_app(usual, resource);
    let changes = by_app(now, resource)
        .into_iter()
        .map(|(name, now)| AppChange {
            name: name.to_owned(),
            now,
            usual: usual.get(name).copied().unwrap_or_default(),
        });
    let mut changes: Vec<_> = changes
        .filter(|change| !change.name.is_empty() && change.growth() > 0)
        .collect();
    changes.sort_by_key(|change| std::cmp::Reverse(change.growth()));
    changes
}

pub(crate) fn read_history(
    store: &Connection,
    host_id: &HostId,
    shown: Range<i64>,
    now_ms: i64,
) -> rusqlite::Result<ActivityHistory> {
    let now = now_ms.div_euclid(MINUTE_MS);
    Ok(ActivityHistory {
        points: shown_points(store, host_id, in_minutes(&shown), now)?,
        patterns: read_patterns(store, host_id, now)?,
    })
}

fn in_minutes(during: &Range<i64>) -> Range<i64> {
    let start = during.start.div_euclid(MINUTE_MS);
    let end = (during.end + MINUTE_MS - 1).div_euclid(MINUTE_MS);
    start..end.max(start + 1)
}

fn read_patterns(store: &Connection, host_id: &HostId, now: i64) -> rusqlite::Result<Patterns> {
    let recorded = points(
        store,
        host_id,
        Step::Minute,
        now - MINUTES_KEPT..now,
        BUCKET,
    )?;
    let recorded = smoothed(&recorded);
    let learned = Usual::learn(&recorded);
    let hours: BTreeSet<i64> = recorded.iter().map(|point| hour_of(point.at_ms)).collect();
    let middle = |hour: &i64| (hour * HOUR + HOUR / 2) * MINUTE_MS;
    let usual: HashMap<i64, UsualHour> = hours
        .iter()
        .filter_map(|hour| Some((*hour, learned.at(middle(hour))?)))
        .collect();
    let mut unusual = Vec::new();
    for resource in Resource::OF_PROCESSES {
        let mut stretches = unusual_stretches(&recorded, &usual, resource);
        stretches.reverse();
        for stretch in stretches.iter_mut().take(EXPLAINED_STRETCHES) {
            let used = read_stretch(store, host_id, &stretch.during, now)?;
            let usual = used.usual.map_or_else(Vec::new, |usual| usual.processes);
            stretch.app = app_changes(&used.processes, &usual, resource)
                .into_iter()
                .next();
        }
        unusual.append(&mut stretches);
    }
    let mut usual: Vec<UsualHour> = usual.into_values().collect();
    usual.sort_by_key(|hour| hour.at_ms);
    Ok(Patterns {
        usual,
        unusual,
        drifts: read_drifts(store, host_id, now)?,
        days: learned.0.len(),
    })
}

struct TypicalDay {
    days: usize,
    total: Load,
    apps: Vec<ProcessInfo>,
}

fn typical_day(
    store: &Connection,
    host_id: &HostId,
    during: &Range<i64>,
) -> rusqlite::Result<TypicalDay> {
    let mut totals = Vec::new();
    let mut apps: HashMap<String, Vec<Load>> = HashMap::new();
    for start in during.clone().step_by(DAY as usize) {
        let day = start..start + DAY;
        let recorded = points(store, host_id, Step::Hour, day.clone(), DAY)?;
        if recorded.iter().map(|part| part.minutes).sum::<u64>() < LEAST_MINUTES_OF_DAY {
            continue;
        }
        let used = usage(store, host_id, Step::Hour, &[day])?.into_processes();
        let mut of_apps: HashMap<&str, Load> = HashMap::new();
        for process in &used {
            let sum = of_apps.entry(process.app_name()).or_default();
            *sum = sum.plus(Load::of_process(process));
        }
        for (name, load) in of_apps {
            apps.entry(name.to_owned()).or_default().push(load);
        }
        totals.extend(recorded.first().map(|day| day.average));
    }
    let days = totals.len();
    let typical = |loads: &[Load]| {
        Load::from_each(|resource| {
            let mut amounts: Vec<u64> = loads.iter().map(|load| load.of(resource)).collect();
            amounts.resize(days, 0);
            amounts.sort_unstable();
            amounts.get(days / 2).copied().unwrap_or_default()
        })
    };
    let apps = apps
        .iter()
        .map(|(name, loads)| process_of(name, typical(loads)));
    Ok(TypicalDay {
        days,
        total: typical(&totals),
        apps: apps.collect(),
    })
}

fn read_drifts(store: &Connection, host_id: &HostId, now: i64) -> rusqlite::Result<Vec<Drift>> {
    let recent = now - RECENT_DAYS * DAY..now;
    let earlier = recent.start - EARLIER_DAYS * DAY..recent.start;
    let (typical, before) = (
        typical_day(store, host_id, &recent)?,
        typical_day(store, host_id, &earlier)?,
    );
    if typical.days < LEAST_DAYS || before.days < LEAST_EARLIER_DAYS {
        return Ok(Vec::new());
    }
    let during = recent.start * MINUTE_MS..recent.end * MINUTE_MS;
    let mut drifts = Vec::new();
    for resource in Resource::OF_PROCESSES {
        let drift = |app: Option<String>, now, before| Drift {
            resource,
            app,
            during: during.clone(),
            now,
            before,
        };
        let (now, usual) = (typical.total.of(resource), before.total.of(resource));
        let has_moved = now > usual + usual / 4 && now > usual + least_drift(resource);
        drifts.extend(has_moved.then(|| drift(None, now, usual)));
        let apps = app_changes(&typical.apps, &before.apps, resource).into_iter();
        let apps = apps.filter(|app| {
            app.now > app.usual + app.usual / 2 && app.growth() > least_app_drift(resource)
        });
        let apps = apps.map(|app| drift(Some(app.name), app.now, app.usual));
        drifts.extend(apps.take(MOST_DRIFTS));
    }
    Ok(drifts)
}

fn least_drift(resource: Resource) -> u64 {
    match resource {
        Resource::Cpu => 500,
        Resource::Network => MIB / 10,
        Resource::Memory | Resource::Disk => 1024 * MIB,
    }
}

fn least_app_drift(resource: Resource) -> u64 {
    match resource {
        Resource::Cpu => 2_000,
        _ => least_drift(resource),
    }
}

pub(crate) fn read_stretch(
    store: &Connection,
    host_id: &HostId,
    during: &Range<i64>,
    now: i64,
) -> rusqlite::Result<StretchUse> {
    let mut during = in_minutes(during);
    let step = Step::finest_since(during.start, now);
    if step == Step::Hour {
        during.start = during.start.div_euclid(HOUR) * HOUR;
    }
    let total_in = |windows: &[Range<i64>], step| -> rusqlite::Result<Load> {
        let mut minutes = 0;
        let mut sum = Load::default();
        for window in windows {
            for point in points(store, host_id, step, window.clone(), DAY)? {
                minutes += point.minutes;
                sum = sum.plus(point.average.times(point.minutes));
            }
        }
        Ok(sum.shared_by(minutes))
    };
    let used = usage(store, host_id, step, std::slice::from_ref(&during))?;
    let usual = match usual_windows(store, host_id, step, &during, now)? {
        Some((compared_with, windows)) => {
            let step = match compared_with {
                ComparedWith::SameTimeOnOtherDays => step,
                ComparedWith::TimeBefore => Step::finest_since(windows[0].start, now),
            };
            Some(UsualUse {
                compared_with,
                total: total_in(&windows, step)?,
                processes: usage(store, host_id, step, &windows)?.into_processes(),
            })
        }
        None => None,
    };
    Ok(StretchUse {
        total: total_in(std::slice::from_ref(&during), step)?,
        processes: used.into_processes(),
        usual,
    })
}

fn usual_windows(
    store: &Connection,
    host_id: &HostId,
    step: Step,
    during: &Range<i64>,
    now: i64,
) -> rusqlite::Result<Option<(ComparedWith, Vec<Range<i64>>)>> {
    let length = during.end - during.start;
    let recorded_in = |window: &Range<i64>| -> rusqlite::Result<bool> {
        let step = if length < DAY {
            step
        } else {
            Step::finest_since(window.start, now)
        };
        let recorded = points(store, host_id, step, window.clone(), DAY)?;
        let minutes: u64 = recorded.iter().map(|point| point.minutes).sum();
        Ok(minutes as i64 >= length / 2)
    };
    let days = MINUTES_KEPT / DAY;
    if length < DAY {
        let mut windows = Vec::new();
        for shift in (1 - days..days).filter(|shift| *shift != 0) {
            let window = during.start + shift * DAY..during.end + shift * DAY;
            if window.end <= now && recorded_in(&window)? {
                windows.push(window);
            }
        }
        if windows.len() >= LEAST_DAYS {
            let compared_with = ComparedWith::SameTimeOnOtherDays;
            return Ok(Some((compared_with, windows)));
        }
    }
    let longest = if length < DAY {
        length
    } else {
        EARLIER_DAYS * DAY
    };
    let before = during.start - longest..during.start;
    let is_known = recorded_in(&before)?;
    Ok(is_known.then(|| (ComparedWith::TimeBefore, vec![before])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::{Program, create_tables, save};

    #[test]
    fn a_nightly_job_is_usual_and_the_same_load_at_noon_is_not() {
        let store = Connection::open_in_memory().unwrap();
        create_tables(&store).unwrap();
        let host_id = HostId::from("host");
        let evening = Local::now().date_naive().and_hms_opt(18, 0, 0).unwrap();
        let now_ms = evening.and_utc().timestamp_millis();
        for minute in (0..6 * DAY).step_by(BUCKET as usize) {
            let at_ms = now_ms - minute * MINUTE_MS;
            let hour = local(at_ms).unwrap().hour();
            let is_busy = hour == 3 || (hour == 12 && minute < DAY);
            let load = Load::from_each(|of| match of {
                Resource::Cpu if is_busy => 8_000,
                Resource::Cpu => 500,
                _ => 0,
            });
            let point = ActivityPoint {
                at_ms,
                minutes: BUCKET as u64,
                average: load,
                peak: load,
            };
            let program = Program {
                name: if hour == 3 { "backup" } else { "server" }.to_owned(),
                exe: None,
                cwd: None,
            };
            save(&store, &host_id, Step::Minute, &point, &[(program, load)]).unwrap();
        }

        let shown = now_ms - DAY * MINUTE_MS..now_ms;
        let found = read_history(&store, &host_id, shown, now_ms).unwrap();
        let [noon] = found.patterns.unusual.as_slice() else {
            panic!("{:?}", found.patterns.unusual);
        };
        let middle = i64::midpoint(noon.during.start, noon.during.end);
        assert_eq!(local(middle).unwrap().hour(), 12);
        let app = noon.app.as_ref().unwrap();
        assert_eq!((app.name.as_str(), app.usual), ("server", 500));
        assert!(app.now > 6_000, "{noon:?}");
    }
}

use crate::process_rows::SampleKey;
use crate::time_bar::Span;
use heft_application::{ActivityHistory, StretchUse, UnusualStretch};
use heft_core::resources::{ProcessInfo, TelemetryHistory, TelemetrySnapshot};
use heft_core::{Load, Resource};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;
const READ_EVERY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Averaging {
    Off,
    #[default]
    Minute,
    FiveMinutes,
}

impl Averaging {
    pub const ALL: [Self; 3] = [Self::Off, Self::Minute, Self::FiveMinutes];

    pub fn length_ms(self) -> i64 {
        match self {
            Self::Off => 0,
            Self::Minute => MINUTE_MS,
            Self::FiveMinutes => 5 * MINUTE_MS,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ActivityRange {
    FiveMinutes,
    Hour,
    #[default]
    Day,
    TwoWeeks,
    Year,
}

impl ActivityRange {
    pub const ALL: [Self; 5] = [
        Self::FiveMinutes,
        Self::Hour,
        Self::Day,
        Self::TwoWeeks,
        Self::Year,
    ];

    fn length_ms(self) -> i64 {
        match self {
            Self::FiveMinutes => 5 * MINUTE_MS,
            Self::Hour => HOUR_MS,
            Self::Day => DAY_MS,
            Self::TwoWeeks => 14 * DAY_MS,
            Self::Year => 365 * DAY_MS,
        }
    }

    pub fn until(self, now_ms: i64) -> Span {
        Span {
            from: now_ms - self.length_ms(),
            to: now_ms,
        }
    }

    pub fn smoothed_over(self, averaging: Averaging) -> i64 {
        let least = match self {
            Self::FiveMinutes | Self::Hour => 0,
            Self::Day => 10 * MINUTE_MS,
            Self::TwoWeeks => HOUR_MS,
            Self::Year => DAY_MS,
        };
        match averaging {
            Averaging::Off => 0,
            _ => averaging.length_ms().max(least),
        }
    }

    fn longest_gap(self) -> i64 {
        match self {
            Self::FiveMinutes => MINUTE_MS,
            Self::Hour | Self::Day => 5 * MINUTE_MS,
            Self::TwoWeeks => HOUR_MS,
            Self::Year => 2 * DAY_MS,
        }
    }

    fn clicked(self, at_ms: i64) -> Span {
        let length = match self {
            Self::FiveMinutes => MINUTE_MS / 6,
            Self::Hour => 2 * MINUTE_MS,
            Self::Day => 10 * MINUTE_MS,
            Self::TwoWeeks => 2 * HOUR_MS,
            Self::Year => DAY_MS,
        };
        Span {
            from: at_ms - length / 2,
            to: at_ms + length / 2,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LinePoint {
    pub at_ms: i64,
    pub amount: f64,
    pub raw: f64,
}

pub struct Chosen {
    pub span: Span,
    pub used: Option<StretchUse>,
    sample: Option<Arc<TelemetrySnapshot>>,
    usual: Option<Arc<Vec<ProcessInfo>>>,
    is_asked: bool,
}

#[derive(Debug, Clone)]
pub struct ShownUse {
    pub sample: Arc<TelemetrySnapshot>,
    pub usual: Option<Arc<Vec<ProcessInfo>>>,
    pub key: SampleKey,
}

impl ShownUse {
    pub fn is_past(&self) -> bool {
        self.key.during.is_some()
    }
}

#[derive(Default)]
pub struct ActivityBar {
    pub range: ActivityRange,
    pub drag_from: Option<i64>,
    pub history: ActivityHistory,
    asked: Option<(ActivityRange, Instant)>,
    chosen: Option<Chosen>,
    averaged: Option<(SampleKey, Arc<TelemetrySnapshot>)>,
}

impl ActivityBar {
    pub fn chosen(&self) -> Option<&Chosen> {
        self.chosen.as_ref()
    }

    pub fn choose(&mut self, span: Option<Span>) {
        self.chosen = span.map(|span| Chosen {
            span,
            used: None,
            sample: None,
            usual: None,
            is_asked: false,
        });
    }

    pub fn click(&mut self, at_ms: i64, resource: Resource) {
        let is_there = |stretch: &&UnusualStretch| stretch.during.contains(&at_ms);
        let unusual = self.unusual(resource).find(is_there);
        let unusual = unusual.map(|stretch| span_of(&stretch.during));
        self.choose(Some(unusual.unwrap_or_else(|| self.range.clicked(at_ms))));
    }

    pub fn show_stretch(&mut self, during: &Range<i64>, now_ms: i64) {
        let span = span_of(during);
        let fits = |range: &ActivityRange| {
            range.until(now_ms).contains(span.from) && *range >= ActivityRange::Day
        };
        let mut ranges = ActivityRange::ALL.into_iter();
        self.range = ranges.find(fits).unwrap_or(ActivityRange::Year);
        self.choose(Some(span));
    }

    pub fn unusual(&self, resource: Resource) -> impl Iterator<Item = &UnusualStretch> {
        let unusual = self.history.patterns.unusual.iter();
        unusual.filter(move |stretch| stretch.resource == resource)
    }

    pub fn history_to_read(&mut self, now_ms: i64) -> Option<Span> {
        let is_current = self
            .asked
            .is_some_and(|(range, asked)| range == self.range && asked.elapsed() < READ_EVERY);
        if is_current {
            return None;
        }
        self.asked = Some((self.range, Instant::now()));
        Some(self.range.until(now_ms))
    }

    pub fn stretch_to_read(&mut self) -> Option<Span> {
        let chosen = self.chosen.as_mut().filter(|chosen| !chosen.is_asked)?;
        chosen.is_asked = true;
        Some(chosen.span)
    }

    pub fn receive_stretch(
        &mut self,
        during: &Range<i64>,
        mut used: StretchUse,
        live: &TelemetryHistory,
    ) {
        let span = span_of(during);
        let Some(chosen) = self.chosen.as_mut().filter(|chosen| chosen.span == span) else {
            return;
        };
        let covered = live.iter().next();
        let covered = covered.is_some_and(|oldest| oldest.timestamp_ms <= span.from);
        let recent = covered.then(|| live.average(span.from..=span.to)).flatten();
        if let Some(recent) = &recent {
            used.total = Load::of_machine(recent);
            used.processes = by_program(&recent.processes);
        }
        let sample = recent.as_ref().or(live.latest());
        let sample = sample.map(|sample| recorded_sample(sample, &used));
        let Some(mut sample) = sample else {
            return;
        };
        sample.timestamp_ms = span.from;
        let usual = used.usual.as_ref();
        let usual = usual.map(|usual| in_same_order(&mut sample.processes, &usual.processes));
        chosen.usual = usual.map(Arc::new);
        chosen.sample = Some(Arc::new(sample));
        chosen.used = Some(used);
    }

    pub fn shown_use(&mut self, live: &TelemetryHistory, averaging: Averaging) -> Option<ShownUse> {
        if let Some(chosen) = &self.chosen
            && let Some(sample) = &chosen.sample
        {
            return Some(ShownUse {
                sample: sample.clone(),
                usual: chosen.usual.clone(),
                key: SampleKey {
                    at_ms: sample.timestamp_ms,
                    during: Some(chosen.span),
                    averaged_ms: 0,
                },
            });
        }
        let latest = live.latest()?;
        let key = SampleKey {
            at_ms: latest.timestamp_ms,
            during: None,
            averaged_ms: averaging.length_ms(),
        };
        let known = self.averaged.take().filter(|(known, _)| *known == key);
        let (_, sample) = match known {
            Some(known) => known,
            None => {
                let from = key.at_ms - key.averaged_ms;
                let average = live.average(from..=key.at_ms);
                (key, Arc::new(average.unwrap_or_else(|| latest.clone())))
            }
        };
        self.averaged = Some((key, sample.clone()));
        Some(ShownUse {
            sample,
            usual: None,
            key,
        })
    }

    pub fn line(
        &self,
        resource: Resource,
        averaging: Averaging,
        live: &TelemetryHistory,
        now_ms: i64,
    ) -> Vec<Vec<LinePoint>> {
        let span = self.range.until(now_ms);
        let window = self.range.smoothed_over(averaging);
        let is_live = self.range == ActivityRange::FiveMinutes;
        let points = if is_live {
            let samples = live.iter();
            let samples = samples.filter(|sample| sample.timestamp_ms >= span.from - window);
            samples.map(|sample| live_point(sample, resource)).collect()
        } else {
            self.recorded_points(resource, live, span)
        };
        let gap = self.range.longest_gap();
        let runs = points.chunk_by(|a, b| b.at_ms - a.at_ms <= gap);
        let around = if is_live {
            (window, 0)
        } else {
            (window / 2, window / 2)
        };
        let smooth = |run| {
            let mut run = smoothed(run, around);
            run.retain(|point: &LinePoint| span.contains(point.at_ms));
            run
        };
        runs.map(smooth).filter(|run| !run.is_empty()).collect()
    }

    fn recorded_points(
        &self,
        resource: Resource,
        live: &TelemetryHistory,
        span: Span,
    ) -> Vec<LinePoint> {
        let recorded = self.history.points.iter();
        let mut points: Vec<LinePoint> = recorded
            .filter(|point| span.contains(point.at_ms))
            .map(|point| LinePoint {
                at_ms: point.at_ms,
                amount: point.average.of(resource) as f64,
                raw: point.peak.of(resource) as f64,
            })
            .collect();
        let last = points.last().map_or(span.from, |point| point.at_ms);
        let fresh = live.iter().map(|sample| live_point(sample, resource));
        let fresh: Vec<LinePoint> = fresh
            .filter(|point| point.at_ms >= last + MINUTE_MS)
            .collect();
        let minutes = fresh.chunk_by(|a, b| a.at_ms / MINUTE_MS == b.at_ms / MINUTE_MS);
        points.extend(minutes.map(|minute| LinePoint {
            at_ms: minute[0].at_ms,
            amount: minute.iter().map(|point| point.amount).sum::<f64>() / minute.len() as f64,
            raw: minute.iter().map(|point| point.raw).fold(0.0, f64::max),
        }));
        points
    }
}

fn span_of(during: &Range<i64>) -> Span {
    Span {
        from: during.start,
        to: during.end,
    }
}

fn live_point(sample: &TelemetrySnapshot, resource: Resource) -> LinePoint {
    let amount = Load::of_machine(sample).of(resource) as f64;
    LinePoint {
        at_ms: sample.timestamp_ms,
        amount,
        raw: amount,
    }
}

fn smoothed(run: &[LinePoint], (before, after): (i64, i64)) -> Vec<LinePoint> {
    let (mut first, mut next, mut sum) = (0, 0, 0.0);
    let average = |point: &LinePoint| {
        while run
            .get(next)
            .is_some_and(|other| other.at_ms <= point.at_ms + after)
        {
            sum += run[next].amount;
            next += 1;
        }
        while run[first].at_ms < point.at_ms - before {
            sum -= run[first].amount;
            first += 1;
        }
        LinePoint {
            amount: sum / (next - first) as f64,
            ..*point
        }
    };
    run.iter().map(average).collect()
}

fn recorded_sample(latest: &TelemetrySnapshot, used: &StretchUse) -> TelemetrySnapshot {
    let mut sample = latest.clone();
    sample.cpu.total_pct = used.total.of(Resource::Cpu) as f32 / 100.0;
    sample.cpu.per_core_pct.clear();
    sample.memory.used_bytes = used.total.of(Resource::Memory);
    sample.memory.swap_total = 0;
    sample.memory.pressure = None;
    sample.network = None;
    sample.processes.clone_from(&used.processes);
    sample
}

fn by_program(processes: &[ProcessInfo]) -> Vec<ProcessInfo> {
    let mut programs: Vec<ProcessInfo> = Vec::new();
    let mut places: HashMap<_, usize> = HashMap::new();
    for process in processes {
        let program = (&process.name, &process.cwd);
        let place = *places.entry(program).or_insert(programs.len());
        let Some(sum) = programs.get_mut(place) else {
            programs.push(ProcessInfo {
                pid: place as u32 + 1,
                start_time: None,
                ppid: None,
                ..process.clone()
            });
            continue;
        };
        let load = Load::of_process(process);
        sum.cpu_pct += process.cpu_pct;
        let memory = sum.effective_memory_bytes() + load.of(Resource::Memory);
        sum.rss_bytes = memory;
        sum.footprint_bytes = None;
        if let Some(traffic) = process.network {
            let known = sum.network.get_or_insert_default();
            known.received_per_sec += traffic.received_per_sec;
            known.sent_per_sec += traffic.sent_per_sec;
        }
    }
    programs
}

fn in_same_order(shown: &mut Vec<ProcessInfo>, usual: &[ProcessInfo]) -> Vec<ProcessInfo> {
    let program = |process: &ProcessInfo| (process.name.clone(), process.cwd.clone());
    let mut unseen: HashMap<_, _> = usual.iter().map(|of| (program(of), of)).collect();
    let mut ordered = Vec::with_capacity(shown.len());
    for process in shown.iter() {
        let usual = unseen.remove(&program(process)).cloned();
        let usual = usual.unwrap_or_else(|| unused(process));
        ordered.push(ProcessInfo {
            pid: process.pid,
            ..usual
        });
    }
    for stopped in usual.iter().filter(|of| unseen.contains_key(&program(of))) {
        let pid = shown.len() as u32 + 1;
        shown.push(ProcessInfo {
            pid,
            ..unused(stopped)
        });
        ordered.push(ProcessInfo {
            pid,
            ..stopped.clone()
        });
    }
    ordered
}

fn unused(process: &ProcessInfo) -> ProcessInfo {
    ProcessInfo {
        name: process.name.clone(),
        exe: process.exe.clone(),
        cwd: process.cwd.clone(),
        ..Default::default()
    }
}

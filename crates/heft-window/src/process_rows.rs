use crate::time_bar::Span;
use heft_core::resources::{ProcessInfo, TelemetryHistory, TelemetrySnapshot};
use heft_core::{HostId, Resource};
use heft_lenses::{CoverageAudit, LensEngine, LensFilters, passes};
use heft_ui::tr;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

pub const TREND_SAMPLES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProcessColumn {
    Name,
    Pid,
    Trend,
    Amount(Resource),
    Lens(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessSort {
    pub column: ProcessColumn,
    pub descending: bool,
}

impl ProcessSort {
    pub fn by(column: ProcessColumn) -> Self {
        let numeric = matches!(column, ProcessColumn::Amount(_) | ProcessColumn::Trend);
        Self {
            column,
            descending: numeric,
        }
    }

    pub fn clicked(self, column: ProcessColumn) -> Self {
        if self.column == column {
            Self {
                descending: !self.descending,
                ..self
            }
        } else {
            Self::by(column)
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SampleKey {
    pub at_ms: i64,
    pub during: Option<Span>,
    pub averaged_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowLayout {
    List,
    Apps,
    Tree,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RowKey {
    Process(u32),
    App(String),
    Group(String),
}

#[derive(Debug, Clone)]
pub struct ProcessRow {
    pub key: RowKey,
    pub index: usize,
    pub depth: usize,
    pub expanded: Option<bool>,
    pub name: String,
    pub pid_text: String,
    amounts: BTreeMap<Resource, Amount>,
    pub marks: Marks,
    pub trend: Vec<f32>,
    pub change: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Amount {
    pub value: u64,
    pub text: String,
}

impl ProcessRow {
    pub fn amount(&self, resource: Resource) -> &Amount {
        &self.amounts[&resource]
    }
}

#[derive(Debug, Clone, PartialEq)]
struct RowsKey {
    host: HostId,
    sample: SampleKey,
    layout: RowLayout,
    sort: ProcessSort,
    query: String,
    group: Option<String>,
    lenses: Vec<String>,
    filters: LensFilters,
    resource: Resource,
    rules: u64,
    revision: u64,
}

pub struct RowsInput<'a> {
    pub snap: &'a TelemetrySnapshot,
    pub sample: SampleKey,
    pub usual: Option<&'a [ProcessInfo]>,
    pub history: &'a TelemetryHistory,
    pub marks: &'a ProcessMarks,
    pub resource: Resource,
    pub layout: RowLayout,
    pub sort: ProcessSort,
    pub query: &'a str,
    pub group: Option<&'a str>,
    pub lenses: &'a [String],
    pub filters: &'a LensFilters,
    pub hold_order: bool,
}

type Marks = Arc<BTreeMap<String, String>>;
type ProcessId = (u32, Option<std::num::NonZeroU64>);

#[derive(Debug, Clone)]
pub struct ProcessMarks {
    host: HostId,
    sample: SampleKey,
    resource: Resource,
    rules: u64,
    known: HashMap<ProcessId, Marks>,
    audit: CoverageAudit,
}

impl ProcessMarks {
    pub fn new(
        previous: Option<&Self>,
        snap: &TelemetrySnapshot,
        sample: SampleKey,
        engine: &LensEngine,
        resource: Resource,
    ) -> Self {
        let host = &snap.host.id;
        let previous = previous.filter(|old| {
            old.host == *host
                && old.resource == resource
                && old.sample.during == sample.during
                && old.rules == engine.revision()
        });
        let classify = |process: &ProcessInfo| {
            let id = (process.pid, process.start_time);
            let known = previous.and_then(|old| old.known.get(&id)).cloned();
            let marks =
                known.unwrap_or_else(|| Arc::new(engine.classify_process(process, resource)));
            (id, marks)
        };
        let known: HashMap<_, _> = snap.processes.iter().map(classify).collect();
        let used = snap.processes.iter().map(|process| {
            let marks = &known[&(process.pid, process.start_time)];
            (&**marks, resource.used_by(process))
        });
        Self {
            host: host.clone(),
            sample,
            resource,
            rules: engine.revision(),
            audit: engine.audit_marks(used, resource),
            known,
        }
    }

    pub fn is_for(
        &self,
        host: &HostId,
        sample: SampleKey,
        engine: &LensEngine,
        resource: Resource,
    ) -> bool {
        self.host == *host
            && self.sample == sample
            && self.rules == engine.revision()
            && self.resource == resource
    }

    pub fn audit(&self) -> &CoverageAudit {
        &self.audit
    }

    fn of(&self, process: &ProcessInfo) -> &Marks {
        &self.known[&(process.pid, process.start_time)]
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProcessRows {
    rows: Vec<ProcessRow>,
    built_for: Option<RowsKey>,
    toggled: HashSet<RowKey>,
    revision: u64,
}

fn amounts<'a>(
    processes: impl Iterator<Item = &'a ProcessInfo> + Clone,
) -> BTreeMap<Resource, Amount> {
    let amount = |resource: Resource| {
        let value = processes.clone().map(|p| resource.used_by(p)).sum();
        let text = match resource {
            Resource::Cpu => format!("{:.1}", value as f64 / 100.0),
            Resource::Network if value == 0 => String::new(),
            _ => resource.unit().format(value),
        };
        (resource, Amount { value, text })
    };
    Resource::OF_PROCESSES.map(amount).into()
}

pub fn rule_for(process: &ProcessInfo) -> String {
    let Some(exe) = process.exe.as_deref() else {
        return process.name.clone();
    };
    match exe.find(".app/") {
        Some(end) => exe[..end + ".app".len()].to_owned(),
        None => exe.to_owned(),
    }
}

impl ProcessRows {
    pub fn rows(&self) -> &[ProcessRow] {
        &self.rows
    }

    pub fn toggle(&mut self, key: &RowKey) {
        if !self.toggled.remove(key) {
            self.toggled.insert(key.clone());
        }
        self.revision += 1;
    }

    pub fn reveal(&mut self, pid: u32, layout: RowLayout, processes: &[ProcessInfo]) {
        let Some(process) = processes.iter().find(|p| p.pid == pid) else {
            return;
        };
        match layout {
            RowLayout::List => {}
            RowLayout::Apps => {
                let key = RowKey::App(process.app_name().to_owned());
                if !self.toggled.contains(&key) {
                    self.toggle(&key);
                }
            }
            RowLayout::Tree if !self.toggled.is_empty() => {
                let mut parent = process.ppid;
                let mut seen = HashSet::new();
                while let Some(id) = parent.filter(|id| seen.insert(*id)) {
                    let key = RowKey::Process(id);
                    if self.toggled.contains(&key) {
                        self.toggle(&key);
                    }
                    parent = processes.iter().find(|p| p.pid == id).and_then(|p| p.ppid);
                }
            }
            RowLayout::Tree => {}
        }
    }

    pub fn refresh(&mut self, input: &RowsInput<'_>) -> bool {
        let key = RowsKey {
            host: input.snap.host.id.clone(),
            sample: input.sample,
            layout: input.layout,
            sort: input.sort,
            query: input.query.to_owned(),
            group: input.group.map(str::to_owned),
            lenses: input.lenses.to_vec(),
            filters: input.filters.clone(),
            resource: input.resource,
            rules: input.marks.rules,
            revision: self.revision,
        };
        if self.built_for.as_ref() == Some(&key) {
            return false;
        }
        let only_values_changed = self.built_for.as_ref().is_some_and(|old| {
            RowsKey {
                sample: SampleKey {
                    at_ms: key.sample.at_ms,
                    ..old.sample
                },
                ..old.clone()
            } == key
        });
        let previous: HashMap<RowKey, usize> = if input.hold_order && only_values_changed {
            self.rows
                .iter()
                .enumerate()
                .map(|(position, row)| (row.key.clone(), position))
                .collect()
        } else {
            HashMap::new()
        };
        self.rows = self.build(input, &previous);
        self.built_for = Some(key);
        true
    }

    fn build(
        &mut self,
        input: &RowsInput<'_>,
        previous: &HashMap<RowKey, usize>,
    ) -> Vec<ProcessRow> {
        let processes = &input.snap.processes;
        let trends = trends(input);
        let search = ProcessSearch::new(input.query);
        let matches: Vec<bool> = processes
            .iter()
            .map(|process| self.matches(process, input, &search))
            .collect();
        let row = |key: RowKey, index: usize, members: &[usize], depth, expanded| {
            let process = &processes[index];
            let marks = input.marks.of(process).clone();
            let grouped = matches!(key, RowKey::App(_));
            let mut trend = vec![0.0; TREND_SAMPLES];
            for &member in members {
                for (sum, value) in trend.iter_mut().zip(&trends[member]) {
                    *sum += value;
                }
            }
            let change = input.usual.map(|usual| {
                let used = |all: &[ProcessInfo]| {
                    let used = members.iter().map(|&i| input.resource.used_by(&all[i]));
                    used.sum::<u64>().cast_signed()
                };
                used(processes) - used(usual)
            });
            ProcessRow {
                name: if process.name.is_empty() {
                    tr!(smaller_processes).to_owned()
                } else if grouped {
                    process.app_name().to_owned()
                } else {
                    process.name.clone()
                },
                change,
                pid_text: if grouped {
                    format!("×{}", members.len())
                } else if input.sample.during.is_some() {
                    String::new()
                } else {
                    process.pid.to_string()
                },
                amounts: amounts(members.iter().map(|&i| &processes[i])),
                key,
                index,
                depth,
                expanded,
                marks,
                trend,
            }
        };
        let arrange = |rows: &mut Vec<ProcessRow>| {
            rows.sort_by(|a, b| compare(a, b, input, processes));
            if !previous.is_empty() {
                rows.sort_by_key(|row| previous.get(&row.key).copied().unwrap_or(usize::MAX));
            }
        };

        match input.layout {
            RowLayout::List => {
                let mut rows: Vec<ProcessRow> = (0..processes.len())
                    .filter(|&i| matches[i])
                    .map(|i| row(RowKey::Process(processes[i].pid), i, &[i], 0, None))
                    .collect();
                arrange(&mut rows);
                rows
            }
            RowLayout::Apps => {
                let mut apps: HashMap<&str, Vec<usize>> = HashMap::new();
                for i in (0..processes.len()).filter(|&i| matches[i]) {
                    apps.entry(processes[i].app_name()).or_default().push(i);
                }
                let mut groups: Vec<(ProcessRow, Vec<usize>)> = apps
                    .into_iter()
                    .map(|(name, mut members)| {
                        members.sort_by_key(|&i| processes[i].pid);
                        let first = members[0];
                        let head = if members.len() == 1 {
                            row(
                                RowKey::Process(processes[first].pid),
                                first,
                                &members,
                                0,
                                None,
                            )
                        } else {
                            let key = RowKey::App(name.to_owned());
                            let open = self.toggled.contains(&key);
                            row(key, first, &members, 0, Some(open))
                        };
                        (head, members)
                    })
                    .collect();
                let mut heads: Vec<ProcessRow> =
                    groups.iter().map(|(head, _)| head.clone()).collect();
                arrange(&mut heads);
                let mut members_of: HashMap<RowKey, Vec<usize>> = groups
                    .drain(..)
                    .map(|(head, members)| (head.key, members))
                    .collect();
                let mut rows = Vec::with_capacity(heads.len());
                for head in heads {
                    let members = members_of.remove(&head.key).unwrap_or_default();
                    let open = head.expanded == Some(true);
                    rows.push(head);
                    if open {
                        let mut children: Vec<ProcessRow> = members
                            .into_iter()
                            .map(|i| row(RowKey::Process(processes[i].pid), i, &[i], 1, None))
                            .collect();
                        arrange(&mut children);
                        rows.append(&mut children);
                    }
                }
                rows
            }
            RowLayout::Tree => {
                let family = Family::new(processes, &matches);
                let mut rows = Vec::with_capacity(processes.len());
                let mut pending: Vec<(usize, usize)> =
                    family.roots.iter().rev().map(|&i| (i, 0)).collect();
                while let Some((i, depth)) = pending.pop() {
                    let key = RowKey::Process(processes[i].pid);
                    let children = &family.children[i];
                    let expanded = (!children.is_empty()).then(|| !self.toggled.contains(&key));
                    let members = if expanded == Some(false) {
                        family.descendants(i)
                    } else {
                        vec![i]
                    };
                    rows.push(row(key, i, &members, depth, expanded));
                    if expanded == Some(true) {
                        pending.extend(children.iter().rev().map(|&child| (child, depth + 1)));
                    }
                }
                rows
            }
        }
    }

    fn matches(
        &self,
        process: &ProcessInfo,
        input: &RowsInput<'_>,
        search: &ProcessSearch,
    ) -> bool {
        let marks = input.marks.of(process);
        passes(input.filters, marks) && search.matches(process, marks, input.lenses, input.group)
    }
}

pub(crate) struct ProcessSearch {
    query: String,
    pattern: Option<regex::Regex>,
}
impl ProcessSearch {
    pub(crate) fn new(raw: &str) -> Self {
        let pattern = raw.strip_prefix("re:").and_then(|expr| {
            regex::RegexBuilder::new(expr)
                .case_insensitive(true)
                .size_limit(512 * 1024)
                .build()
                .ok()
        });
        Self {
            query: raw.to_lowercase(),
            pattern,
        }
    }
    fn text(&self, text: &str) -> bool {
        match &self.pattern {
            Some(re) => re.is_match(text),
            None => text.to_lowercase().contains(&self.query),
        }
    }

    pub(crate) fn matches(
        &self,
        p: &ProcessInfo,
        marks: &BTreeMap<String, String>,
        lenses: &[String],
        group: Option<&str>,
    ) -> bool {
        group.is_none_or(|name| name == p.name)
            && (self.includes(p)
                || lenses
                    .iter()
                    .any(|name| marks.get(name).is_some_and(|mark| self.text(mark))))
    }

    pub(crate) fn includes(&self, p: &ProcessInfo) -> bool {
        if self.query.is_empty() {
            return true;
        }
        if let Some((key, value)) = self.query.split_once(':') {
            match key {
                "pid" => return value.parse() == Ok(p.pid),
                "ppid" => return p.ppid.is_some_and(|id| value.parse() == Ok(id)),
                "user" => {
                    return p
                        .user
                        .as_ref()
                        .is_some_and(|u| u.eq_ignore_ascii_case(value));
                }
                "state" => return p.status.to_lowercase().starts_with(value),
                "cpu" => return value.parse::<f32>().is_ok_and(|n| p.cpu_pct >= n),
                "mem" => {
                    return value
                        .parse::<u64>()
                        .is_ok_and(|n| p.effective_memory_bytes() / 1_048_576 >= n);
                }
                _ => {}
            }
        }
        self.text(&p.name)
            || self.text(&p.pid.to_string())
            || p.exe.as_deref().is_some_and(|s| self.text(s))
            || p.cwd.as_deref().is_some_and(|s| self.text(s))
            || p.serves_app.as_deref().is_some_and(|s| self.text(s))
    }
}

struct Family {
    roots: Vec<usize>,
    children: Vec<Vec<usize>>,
}

impl Family {
    fn new(processes: &[ProcessInfo], matches: &[bool]) -> Self {
        let by_pid: HashMap<u32, usize> = processes
            .iter()
            .enumerate()
            .map(|(i, p)| (p.pid, i))
            .collect();
        let parent_of = |i: usize| {
            let parent = *by_pid.get(&processes[i].ppid?)?;
            (parent != i).then_some(parent)
        };
        let mut kept = vec![false; processes.len()];
        for i in (0..processes.len()).filter(|&i| matches[i]) {
            let mut current = Some(i);
            while let Some(node) = current.filter(|&node| !kept[node]) {
                kept[node] = true;
                current = parent_of(node);
            }
        }
        let mut children = vec![Vec::new(); processes.len()];
        let mut roots = Vec::new();
        let mut order: Vec<usize> = (0..processes.len()).filter(|&i| kept[i]).collect();
        order.sort_by_key(|&i| processes[i].pid);
        for i in order {
            let mut ancestor = parent_of(i);
            let mut steps = 0;
            while let Some(node) = ancestor.filter(|&node| node != i && steps < processes.len()) {
                ancestor = parent_of(node);
                steps += 1;
            }
            match parent_of(i) {
                Some(parent) if ancestor.is_none() => children[parent].push(i),
                _ => roots.push(i),
            }
        }
        Self { roots, children }
    }

    fn descendants(&self, root: usize) -> Vec<usize> {
        let mut found = vec![root];
        let mut next = 0;
        while next < found.len() {
            found.extend(&self.children[found[next]]);
            next += 1;
        }
        found
    }
}

fn trends(input: &RowsInput<'_>) -> Vec<Vec<f32>> {
    let processes = &input.snap.processes;
    let by_pid: HashMap<ProcessId, usize> = processes
        .iter()
        .enumerate()
        .map(|(i, p)| ((p.pid, p.start_time), i))
        .collect();
    let mut trends = vec![vec![0.0; TREND_SAMPLES]; processes.len()];
    if input.sample.during.is_some() {
        return trends;
    }
    let recent: Vec<&TelemetrySnapshot> = input
        .history
        .iter()
        .rev()
        .filter(|s| s.timestamp_ms <= input.snap.timestamp_ms && !s.processes.is_empty())
        .take(TREND_SAMPLES)
        .collect();

    let offset = TREND_SAMPLES - recent.len();
    for (slot, sample) in recent.iter().rev().enumerate() {
        for process in &sample.processes {
            if let Some(&i) = by_pid.get(&(process.pid, process.start_time)) {
                trends[i][offset + slot] = input.resource.used_by(process) as f32;
            }
        }
    }
    for trend in &mut trends {
        let earliest = trend.get(offset).copied().unwrap_or_default();
        trend[..offset].fill(earliest);
    }
    trends
}

fn compare(a: &ProcessRow, b: &ProcessRow, input: &RowsInput<'_>, all: &[ProcessInfo]) -> Ordering {
    let sort = input.sort;
    let text = |a: &str, b: &str| a.to_lowercase().cmp(&b.to_lowercase());
    let optional = |a: Option<&String>, b: Option<&String>| match (a, b) {
        (Some(a), Some(b)) => {
            let order = text(a, b);
            if sort.descending {
                order.reverse()
            } else {
                order
            }
        }
        (a, b) => a.is_none().cmp(&b.is_none()),
    };
    let directed = |order: Ordering| {
        if sort.descending {
            order.reverse()
        } else {
            order
        }
    };
    let order = match sort.column {
        ProcessColumn::Name => directed(text(&a.name, &b.name)),
        ProcessColumn::Pid => directed(all[a.index].pid.cmp(&all[b.index].pid)),
        ProcessColumn::Amount(resource) => {
            directed(a.amount(resource).value.cmp(&b.amount(resource).value))
        }
        ProcessColumn::Trend => {
            let trend = |row: &ProcessRow| row.trend.iter().sum::<f32>();
            let order = a.change.cmp(&b.change);
            directed(order.then(trend(a).total_cmp(&trend(b))))
        }
        ProcessColumn::Lens(index) => {
            let name = input.lenses.get(index);
            let mark = |row: &ProcessRow| name.and_then(|name| row.marks.get(name)).cloned();
            optional(mark(a).as_ref(), mark(b).as_ref())
        }
    };
    order.then_with(|| all[a.index].pid.cmp(&all[b.index].pid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_core::resources::{HostInfo, MemorySnapshot, ProcessTraffic};
    use heft_lenses::starter_config;

    fn process(pid: u32, ppid: u32, name: &str, exe: &str, cpu: f32, memory: u64) -> ProcessInfo {
        ProcessInfo {
            start_time: std::num::NonZeroU64::new(1),
            pid,
            ppid: Some(ppid),
            name: name.into(),
            exe: Some(exe.into()),
            cwd: None,
            cpu_pct: cpu,
            rss_bytes: memory,
            disk_bytes_per_sec: None,
            footprint_bytes: None,
            status: String::new(),
            user: None,
            network: None,
            serves_app: None,
        }
    }

    fn sample(timestamp_ms: i64, processes: Vec<ProcessInfo>) -> TelemetrySnapshot {
        TelemetrySnapshot {
            timestamp_ms,
            host: HostInfo {
                core_count: 8,
                total_memory: 1,
                ..Default::default()
            },
            memory: MemorySnapshot {
                total_bytes: 1,
                used_bytes: 1,
                ..Default::default()
            },
            processes,
            ..Default::default()
        }
    }

    struct Bench {
        engine: LensEngine,
        history: TelemetryHistory,
        rows: ProcessRows,
        layout: RowLayout,
        sort: ProcessSort,
        lenses: Vec<String>,
        filters: LensFilters,
        hold: bool,
    }

    impl Bench {
        fn new(layout: RowLayout) -> Self {
            Self {
                engine: LensEngine::new(starter_config("/Users/example")).unwrap(),
                history: TelemetryHistory::new(300),
                rows: ProcessRows::default(),
                layout,
                sort: ProcessSort::by(ProcessColumn::Amount(Resource::Cpu)),
                lenses: vec!["Tool".into(), "Project".into()],
                filters: LensFilters::new(),
                hold: false,
            }
        }

        fn show(&mut self, snap: &TelemetrySnapshot, query: &str) -> bool {
            let sample = SampleKey {
                at_ms: snap.timestamp_ms,
                ..SampleKey::default()
            };
            let marks = ProcessMarks::new(None, snap, sample, &self.engine, Resource::Cpu);
            self.rows.refresh(&RowsInput {
                snap,
                sample,
                usual: None,
                history: &self.history,
                marks: &marks,
                resource: Resource::Cpu,
                layout: self.layout,
                sort: self.sort,
                query,
                group: None,
                lenses: &self.lenses,
                filters: &self.filters,
                hold_order: self.hold,
            })
        }

        fn pids(&self) -> Vec<&str> {
            self.rows
                .rows()
                .iter()
                .map(|r| r.pid_text.as_str())
                .collect()
        }
    }

    fn plain(pid: u32, cpu: f32) -> ProcessInfo {
        process(pid, 1, &format!("p{pid}"), "/x/p", cpu, u64::from(pid))
    }

    #[test]
    fn unchanged_input_does_no_work_and_ties_keep_a_fixed_order() {
        let mut bench = Bench::new(RowLayout::List);
        let snap = sample(1, vec![plain(7, 1.0), plain(3, 1.0), plain(5, 9.0)]);
        assert!(bench.show(&snap, ""));
        assert!(!bench.show(&snap, ""));
        assert_eq!(bench.pids(), ["5", "3", "7"]);
        bench.sort = bench.sort.clicked(ProcessColumn::Amount(Resource::Cpu));
        assert!(bench.show(&snap, ""));
        assert_eq!(bench.pids(), ["3", "7", "5"]);
        bench.sort = bench.sort.clicked(ProcessColumn::Amount(Resource::Memory));
        bench.show(&snap, "");
        assert_eq!(bench.pids(), ["7", "5", "3"]);
        bench.show(&snap, "p5");
        assert_eq!(bench.pids(), ["5"]);
    }

    #[test]
    fn network_use_is_listed_added_up_and_sorted() {
        let mut bench = Bench::new(RowLayout::Apps);
        let using = |pid, name: &str, received_per_sec| ProcessInfo {
            network: Some(ProcessTraffic {
                received_per_sec,
                sent_per_sec: 24,
            }),
            ..process(pid, 1, name, "/x/p", 1.0, 1)
        };
        let quiet = plain(9, 50.0);
        let snap = sample(
            1,
            vec![using(1, "sync", 1000), using(2, "sync", 2024), quiet],
        );
        bench.sort = ProcessSort::by(ProcessColumn::Amount(Resource::Network));
        bench.show(&snap, "");
        let shown = bench.rows.rows().iter();
        let texts: Vec<_> = shown
            .map(|row| row.amount(Resource::Network).text.as_str())
            .collect();
        assert_eq!(texts, ["3.00 KiB/s", ""]);
    }

    #[test]
    fn held_order_updates_values_and_appends_new_processes() {
        let mut bench = Bench::new(RowLayout::List);
        bench.show(
            &sample(1, vec![plain(1, 9.0), plain(2, 5.0), plain(3, 1.0)]),
            "",
        );
        bench.hold = true;
        bench.show(
            &sample(2, vec![plain(1, 0.0), plain(3, 8.0), plain(4, 99.0)]),
            "",
        );
        assert_eq!(bench.pids(), ["1", "3", "4"]);
        assert_eq!(bench.rows.rows()[1].amount(Resource::Cpu).text, "8.0");
        bench.hold = false;
        bench.show(
            &sample(3, vec![plain(1, 0.0), plain(3, 8.0), plain(4, 99.0)]),
            "",
        );
        assert_eq!(bench.pids(), ["4", "3", "1"]);
    }

    #[test]
    fn lenses_sort_search_and_filter_processes() {
        let mut bench = Bench::new(RowLayout::List);
        let at = |pid, exe: &str| process(pid, 0, "p", exe, 1.0, 1);
        let snap = sample(
            1,
            vec![
                at(1, "/opt/unknown"),
                at(2, "/Users/example/.cargo/bin/cargo"),
                at(3, "/Users/example/repos/heft/target/debug/app"),
            ],
        );
        bench.sort = ProcessSort::by(ProcessColumn::Lens(1));
        bench.show(&snap, "");
        assert_eq!(bench.pids()[0], "3");
        bench.show(&snap, "rust");
        assert_eq!(bench.pids(), ["3", "2"]);
        bench.filters.insert("Project".into(), Some("heft".into()));
        bench.show(&snap, "");
        assert_eq!(bench.pids(), ["3"]);
    }

    #[test]
    fn a_mark_covers_the_whole_app_or_the_one_program() {
        let of = |exe| rule_for(&process(1, 0, "Web", exe, 1.0, 1));
        let helper = "/Applications/Web.app/Contents/Frameworks/H.app/Contents/MacOS/h";
        assert_eq!(of(helper), "/Applications/Web.app");
        assert_eq!(of("/usr/bin/web"), "/usr/bin/web");
        let mut unknown = process(1, 0, "Web", "/x", 1.0, 1);
        unknown.exe = None;
        assert_eq!(rule_for(&unknown), "Web");
    }

    #[test]
    fn helpers_group_under_the_outermost_app() {
        let helper = "/Applications/Web.app/Contents/Frameworks/WebHelper.app/Contents/MacOS/h";
        let mut bench = Bench::new(RowLayout::Apps);
        let snap = sample(
            1,
            vec![
                process(
                    1,
                    0,
                    "Web",
                    "/Applications/Web.app/Contents/MacOS/Web",
                    1.0,
                    10,
                ),
                process(2, 1, "WebHelper", helper, 2.0, 20),
                process(3, 1, "WebHelper", helper, 3.0, 30),
                process(4, 0, "solo", "/usr/bin/solo", 4.0, 5),
            ],
        );
        bench.show(&snap, "");
        assert_eq!(bench.pids(), ["×3", "4"]);
        let group = bench.rows.rows()[0].clone();
        assert_eq!(
            (group.name.as_str(), group.amount(Resource::Memory).value),
            ("Web", 60)
        );
        bench.rows.toggle(&group.key);
        bench.show(&snap, "");
        assert_eq!(bench.pids(), ["×3", "3", "2", "1", "4"]);
    }

    #[test]
    fn tree_survives_loops_and_keeps_ancestors_of_matches() {
        let mut bench = Bench::new(RowLayout::Tree);
        let child = |pid, ppid, cpu| process(pid, ppid, &format!("p{pid}"), "/x/p", cpu, 1);
        let snap = sample(
            1,
            vec![
                child(1, 0, 1.0),
                child(2, 1, 2.0),
                child(3, 2, 4.0),
                child(8, 9, 1.0),
                child(9, 8, 1.0),
            ],
        );
        bench.show(&snap, "");
        let mut shown = bench.pids();
        shown.sort_unstable();
        assert_eq!(shown, ["1", "2", "3", "8", "9"]);
        bench.show(&snap, "p3");
        assert_eq!(bench.pids(), ["1", "2", "3"]);
        bench.rows.toggle(&RowKey::Process(1));
        bench.show(&snap, "");
        let root = &bench.rows.rows()[0];
        assert_eq!(
            (root.expanded, root.amount(Resource::Cpu).text.as_str()),
            (Some(false), "7.0")
        );
    }

    #[test]
    fn trends_follow_one_process_across_samples() {
        let mut bench = Bench::new(RowLayout::List);
        for tick in 1..=3 {
            bench
                .history
                .push(sample(tick, vec![plain(1, tick as f32)]));
        }
        let snap = bench.history.latest().unwrap().clone();
        bench.show(&snap, "");
        let trend = &bench.rows.rows()[0].trend;
        assert_eq!(trend[TREND_SAMPLES - 3..], [100.0, 200.0, 300.0]);
        assert!(trend[..TREND_SAMPLES - 3].iter().all(|&v| v == 100.0));
    }
}

use crate::time_bar::Span;
use heft_core::resources::{ProcessId, ProcessInfo, TelemetryHistory, TelemetrySnapshot};
use heft_core::tree::{VirtualNode, VirtualNodeKind, VirtualTree};
use heft_core::{HostId, Resource};
use heft_lenses::{CoverageAudit, LensEngine, ProcessGrouping};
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RowKey {
    Process(ProcessId),
    Group(String),
}

#[derive(Debug, Clone)]
pub struct ProcessRow {
    pub key: RowKey,
    pub index: usize,
    pub(crate) node: usize,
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
    layout: ProcessGrouping,
    sort: ProcessSort,
    version: u64,
    root: usize,
    lenses: Vec<String>,
    resource: Resource,
    revision: u64,
}

pub struct RowsInput<'a> {
    pub snap: &'a TelemetrySnapshot,
    pub sample: SampleKey,
    pub usual: Option<&'a [ProcessInfo]>,
    pub history: &'a TelemetryHistory,
    pub tree: &'a VirtualTree,
    pub root: usize,
    pub version: u64,
    pub resource: Resource,
    pub layout: ProcessGrouping,
    pub sort: ProcessSort,
    pub lenses: &'a [String],
    pub hold_order: bool,
}

type Marks = Arc<BTreeMap<String, String>>;
#[derive(Debug, Clone, PartialEq, Eq)]
struct MarkInputs {
    name: String,
    exe: Option<Arc<str>>,
    cwd: Option<Arc<str>>,
}

#[derive(Debug, Clone)]
pub struct ProcessMarks {
    host: HostId,
    sample: SampleKey,
    resource: Resource,
    rules: u64,
    known: HashMap<ProcessId, (MarkInputs, Marks)>,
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
            let id = process.identity();
            let inputs = MarkInputs {
                name: process.name.clone(),
                exe: process.exe.clone(),
                cwd: process.cwd.clone(),
            };
            let known = previous
                .and_then(|old| old.known.get(&id))
                .filter(|(prior, _)| prior == &inputs)
                .map(|(_, marks)| marks.clone());
            let marks =
                known.unwrap_or_else(|| Arc::new(engine.classify_process(process, resource)));
            (id, (inputs, marks))
        };
        let known: HashMap<_, _> = snap.processes.iter().map(classify).collect();
        let used = snap.processes.iter().map(|process| {
            let marks = &known[&process.identity()].1;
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

    pub(crate) fn of(&self, process: &ProcessInfo) -> &Marks {
        &self.known[&process.identity()].1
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

    pub fn reveal(&mut self, pid: ProcessId, tree: &VirtualTree) {
        let Some(id) = tree
            .nodes
            .iter()
            .position(|node| matches!(node.kind,VirtualNodeKind::Process{id:p} if p==pid))
        else {
            return;
        };
        for ancestor in tree.path_to_root(id) {
            let node = &tree.nodes[ancestor];
            if node.children.is_empty() || ancestor == tree.root {
                continue;
            }
            let key = RowKey::from(node);
            if self.toggled.contains(&key)
                == matches!(node.kind, VirtualNodeKind::ProcessFamily { .. })
            {
                self.toggle(&key);
            }
        }
    }

    pub fn refresh(&mut self, input: &RowsInput<'_>) -> bool {
        let key = RowsKey {
            host: input.snap.host.id.clone(),
            sample: input.sample,
            layout: input.layout,
            sort: input.sort,
            version: input.version,
            root: input.root,
            lenses: input.lenses.to_vec(),
            resource: input.resource,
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
                version: key.version,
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
        let tree = input.tree;
        let indices: HashMap<_, _> = processes
            .iter()
            .enumerate()
            .map(|(i, p)| (p.identity(), i))
            .collect();
        let row = |node: &VirtualNode, depth| {
            let key = RowKey::from(node);
            let family = matches!(node.kind, VirtualNodeKind::ProcessFamily { .. });
            let expanded =
                (!node.children.is_empty()).then(|| self.toggled.contains(&key) != family);
            let members = match key {
                RowKey::Process(pid) if expanded != Some(false) => vec![indices[&pid]],
                _ => member_indices(node, tree, &indices),
            };
            let grouped = matches!(key, RowKey::Group(_));
            let index = match key {
                RowKey::Process(pid) => indices[&pid],
                _ => *members.iter().min_by_key(|&&i| processes[i].pid).unwrap(),
            };
            let process = &processes[index];
            let marks = Arc::new(node.marks.clone());
            let mut trend = vec![0.0; TREND_SAMPLES];
            for &member in &members {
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
                name: if let VirtualNodeKind::ProcessGroup { name } = &node.kind {
                    name.clone()
                } else if grouped {
                    node.label.clone()
                } else if process.name.is_empty() {
                    tr!(smaller_processes).to_owned()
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
                node: node.id,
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

        let mut rows = Vec::with_capacity(processes.len());
        let mut pending = Vec::new();
        let push = |id: usize, depth, pending: &mut Vec<ProcessRow>| {
            let parent = &tree.nodes[id];
            let mut children: Vec<_> = parent
                .children
                .iter()
                .map(|&i| &tree.nodes[i])
                .filter(|child| id == input.root || !is_own_usage(parent, child))
                .map(|node| row(node, depth))
                .collect();
            arrange(&mut children);
            pending.extend(children.into_iter().rev());
        };
        push(input.root, 0, &mut pending);
        while let Some(next) = pending.pop() {
            if next.expanded == Some(true) {
                push(next.node, next.depth + 1, &mut pending);
            }
            rows.push(next);
        }
        rows
    }
}

fn is_own_usage(parent: &VirtualNode, child: &VirtualNode) -> bool {
    matches!((&parent.kind,&child.kind),
        (VirtualNodeKind::ProcessFamily {id: a}, VirtualNodeKind::Process { id: b }) if a == b)
}

fn member_indices(
    node: &VirtualNode,
    tree: &VirtualTree,
    indices: &HashMap<ProcessId, usize>,
) -> Vec<usize> {
    let mut members = Vec::with_capacity(node.item_count as usize);
    let mut pending = vec![node.id];
    while let Some(id) = pending.pop() {
        let child = &tree.nodes[id];
        if let VirtualNodeKind::Process { id: pid } = child.kind {
            members.push(indices[&pid]);
        }
        pending.extend(child.children.iter().copied());
    }
    members
}

impl From<&VirtualNode> for RowKey {
    fn from(node: &VirtualNode) -> Self {
        match node.kind {
            VirtualNodeKind::Process { id: pid } | VirtualNodeKind::ProcessFamily { id: pid } => {
                RowKey::Process(pid)
            }
            _ => RowKey::Group(node.address.clone()),
        }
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
    ) -> bool {
        self.includes(p)
            || lenses
                .iter()
                .any(|name| marks.get(name).is_some_and(|mark| self.text(mark)))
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

fn trends(input: &RowsInput<'_>) -> Vec<Vec<f32>> {
    let processes = &input.snap.processes;
    let by_pid: HashMap<ProcessId, usize> = processes
        .iter()
        .enumerate()
        .map(|(i, p)| (p.identity(), i))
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
            if let Some(&i) = by_pid.get(&process.identity()) {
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
    use heft_lenses::{LensFilters, LensRoute, starter_config};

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
        layout: ProcessGrouping,
        sort: ProcessSort,
        lenses: Vec<String>,
        filters: LensFilters,
        hold: bool,
        last: Option<VirtualTree>,
        version: u64,
    }

    impl Bench {
        fn new(layout: ProcessGrouping) -> Self {
            Self {
                engine: LensEngine::new(starter_config("/Users/example")).unwrap(),
                history: TelemetryHistory::new(300),
                rows: ProcessRows::default(),
                layout,
                sort: ProcessSort::by(ProcessColumn::Amount(Resource::Cpu)),
                lenses: vec!["Tool".into(), "Project".into()],
                filters: LensFilters::new(),
                hold: false,
                last: None,
                version: 0,
            }
        }

        fn show(&mut self, snap: &TelemetrySnapshot, query: &str) -> bool {
            let sample = SampleKey {
                at_ms: snap.timestamp_ms,
                ..SampleKey::default()
            };
            let search = ProcessSearch::new(query);
            let route = LensRoute {
                filters: self.filters.clone(),
                ..Default::default()
            };
            let tree = self.layout.project(
                &snap.processes,
                &route,
                Resource::Cpu,
                |p| self.engine.classify_process(p, Resource::Cpu),
                |p, m| search.matches(p, m, &self.lenses),
            );
            if self.last.as_ref() != Some(&tree) {
                self.version += 1;
                self.last = Some(tree.clone());
            }
            self.rows.refresh(&RowsInput {
                snap,
                sample,
                usual: None,
                history: &self.history,
                tree: &tree,
                root: tree.root,
                version: self.version,
                resource: Resource::Cpu,
                layout: self.layout,
                sort: self.sort,
                lenses: &self.lenses,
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
        let mut bench = Bench::new(ProcessGrouping::List);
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
        let mut bench = Bench::new(ProcessGrouping::Apps);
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
        let mut bench = Bench::new(ProcessGrouping::List);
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
        let mut bench = Bench::new(ProcessGrouping::List);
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
        let mut bench = Bench::new(ProcessGrouping::Apps);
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
        let mut bench = Bench::new(ProcessGrouping::Tree);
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
        bench
            .rows
            .toggle(&RowKey::Process(snap.processes[0].identity()));
        bench.show(&snap, "");
        let root = &bench.rows.rows()[0];
        assert_eq!(
            (root.expanded, root.amount(Resource::Cpu).text.as_str()),
            (Some(false), "7.0")
        );
    }

    #[test]
    fn trends_follow_one_process_across_samples() {
        let mut bench = Bench::new(ProcessGrouping::List);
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

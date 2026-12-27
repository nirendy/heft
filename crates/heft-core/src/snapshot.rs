use crate::HostId;
const NO_FOLDER: &str = "(processes)";

pub struct CaptureData<'a> {
    pub disk: Option<&'a DiskTree>,
    pub telemetry: Option<TelemetrySnapshot>,
    pub telemetry_history: Vec<TelemetrySnapshot>,
}
use crate::format::normalize_path;
use crate::resource::{AmountUnit, Resource, cpu_hundredths};
use crate::resources::{NetworkSnapshot, ProcessInfo, TelemetrySnapshot};
use crate::tree::{
    DiskTree, NONE, NodeId, NodeKind, VirtualNode, VirtualNodeId, VirtualNodeKind, VirtualTree,
};
use chrono::{TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotScope(BTreeSet<Resource>);

impl SnapshotScope {
    pub fn all() -> Self {
        Resource::ALL.into_iter().collect()
    }

    pub fn telemetry_only() -> Self {
        Resource::OF_PROCESSES.into_iter().collect()
    }

    pub fn only(resource: Resource) -> Self {
        Self([resource].into())
    }

    pub fn includes(&self, resource: Resource) -> bool {
        self.0.contains(&resource)
    }

    pub fn includes_processes(&self) -> bool {
        Resource::OF_PROCESSES.iter().any(|&r| self.includes(r))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn badges(&self) -> Vec<&'static str> {
        self.0.iter().map(|resource| resource.label()).collect()
    }
}

impl FromIterator<Resource> for SnapshotScope {
    fn from_iter<I: IntoIterator<Item = Resource>>(resources: I) -> Self {
        Self(resources.into_iter().collect())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotMeta {
    pub id: String,
    pub host_id: HostId,
    pub host_name: String,
    pub root_path: String,
    pub created_at_ms: i64,
    pub label: String,
    pub total_bytes: u64,
    pub total_files: u64,
    pub node_count: usize,
    #[serde(default)]
    pub has_disk: bool,
    #[serde(default)]
    pub has_cpu: bool,
    #[serde(default)]
    pub has_memory: bool,
    #[serde(default)]
    pub has_network: bool,
    #[serde(default)]
    pub process_count: usize,
    #[serde(default)]
    pub cpu_pct: Option<f32>,
    #[serde(default)]
    pub mem_used_bytes: Option<u64>,
    #[serde(default)]
    pub mem_total_bytes: Option<u64>,
    #[serde(default)]
    pub swap_used_bytes: Option<u64>,
    #[serde(default)]
    pub load_avg: Option<[f64; 3]>,
    #[serde(default)]
    pub network: Option<NetworkSnapshot>,
    #[serde(default)]
    pub pinned: bool,
}

impl SnapshotMeta {
    pub fn includes(&self, resource: Resource) -> bool {
        match resource {
            Resource::Disk => self.has_disk || self.node_count > 0,
            Resource::Cpu => self.has_cpu || self.cpu_pct.is_some(),
            Resource::Memory => self.has_memory || self.mem_used_bytes.is_some(),
            Resource::Network => self.has_network,
        }
    }

    pub fn main_resource(&self) -> Resource {
        let by_interest = [Resource::Disk, Resource::Memory, Resource::Cpu];
        let mut included = by_interest.into_iter().filter(|&r| self.includes(r));
        included.next().unwrap_or(Resource::Network)
    }

    pub fn amount(&self, resource: Resource) -> u64 {
        match resource {
            Resource::Disk => self.total_bytes,
            Resource::Cpu => cpu_hundredths(self.cpu_pct.unwrap_or_default()) as u64,
            Resource::Memory => self.mem_used_bytes.unwrap_or_default(),
            Resource::Network => self.network.unwrap_or_default().per_sec(),
        }
    }

    pub fn scope(&self) -> SnapshotScope {
        let all = Resource::ALL.into_iter();
        all.filter(|&r| self.includes(r)).collect()
    }

    pub fn scope_badges(&self) -> Vec<&'static str> {
        self.scope().badges()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostSnapshot {
    pub meta: SnapshotMeta,
    #[serde(default)]
    pub disk: Option<DiskTree>,
    #[serde(default)]
    pub telemetry: Option<TelemetrySnapshot>,
    #[serde(default)]
    pub telemetry_history: Vec<TelemetrySnapshot>,
}

impl HostSnapshot {
    pub fn capture(
        host_id: HostId,
        host_name: impl Into<String>,
        label: impl Into<String>,
        input: CaptureData<'_>,
        scope: SnapshotScope,
        max_nodes: usize,
    ) -> Self {
        let CaptureData {
            disk,
            telemetry,
            mut telemetry_history,
        } = input;
        let host_name = host_name.into();
        let label_raw = label.into();
        let now_ms = Utc::now().timestamp_millis();

        let disk_tree = if scope.includes(Resource::Disk) {
            disk.map(|d| {
                if max_nodes > 0 && d.nodes.len() > max_nodes {
                    d.compact(max_nodes)
                } else {
                    d.clone()
                }
            })
        } else {
            None
        };

        let want_telemetry = scope.includes_processes();
        let telemetry = if want_telemetry { telemetry } else { None };
        if !want_telemetry {
            telemetry_history.clear();
        } else if telemetry_history.len() > 60 {
            let drain = telemetry_history.len() - 60;
            telemetry_history.drain(..drain);
        }

        let has_disk = disk_tree.is_some();
        let has_cpu = scope.includes(Resource::Cpu) && telemetry.is_some();
        let has_memory = scope.includes(Resource::Memory) && telemetry.is_some();
        let network = telemetry
            .as_ref()
            .filter(|_| scope.includes(Resource::Network))
            .and_then(|telemetry| telemetry.network);

        let root_path = disk_tree
            .as_ref()
            .map(|d| {
                if d.root_path.is_empty() {
                    "/".to_string()
                } else {
                    d.root_path.clone()
                }
            })
            .unwrap_or_else(|| NO_FOLDER.to_string());

        let ts_slug = Utc
            .timestamp_millis_opt(now_ms)
            .single()
            .map(|dt| dt.format("%Y%m%d-%H%M%S").to_string())
            .unwrap_or_else(|| format!("{now_ms}"));
        let host_slug: String = host_id
            .as_str()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        let tail = (now_ms.unsigned_abs()) % 1000;
        let id = format!("{ts_slug}-{host_slug}-{tail:03}");

        let captured = [
            (Resource::Disk, has_disk),
            (Resource::Cpu, has_cpu),
            (Resource::Memory, has_memory),
            (Resource::Network, network.is_some()),
        ];
        let captured = captured.into_iter().filter(|(_, held)| *held);
        let effective_scope: SnapshotScope = captured.map(|(resource, _)| resource).collect();
        let label = if label_raw.trim().is_empty() {
            if has_disk {
                format!("{host_name} · {root_path}")
            } else {
                let parts = effective_scope.badges().join(" & ");
                format!(
                    "{host_name} · {}",
                    if parts.is_empty() { "Snapshot" } else { &parts }
                )
            }
        } else {
            label_raw.trim().to_string()
        };

        let (total_bytes, total_files, node_count) = match &disk_tree {
            Some(d) => (d.total_bytes(), d.total_files(), d.nodes.len()),
            None => (0, 0, 0),
        };

        let (cpu_pct, mem_used_bytes, mem_total_bytes, swap_used_bytes, load_avg, process_count) =
            match &telemetry {
                Some(t) => (
                    has_cpu.then_some(t.cpu.total_pct),
                    has_memory.then_some(t.memory.used_bytes),
                    has_memory.then_some(t.memory.total_bytes),
                    has_memory.then_some(t.memory.swap_used),
                    has_cpu.then_some(t.cpu.load_avg),
                    t.processes.len(),
                ),
                None => (None, None, None, None, None, 0),
            };

        let meta = SnapshotMeta {
            id,
            host_id,
            host_name,
            root_path,
            created_at_ms: now_ms,
            label,
            total_bytes,
            total_files,
            node_count,
            has_disk,
            has_cpu,
            has_memory,
            has_network: network.is_some(),
            process_count,
            cpu_pct,
            mem_used_bytes,
            mem_total_bytes,
            swap_used_bytes,
            load_avg,
            network,
            pinned: false,
        };

        Self {
            meta,
            disk: disk_tree,
            telemetry,
            telemetry_history,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChangeMetric {
    #[default]
    Growth,
    Shrink,
    AbsChange,
}

impl ChangeMetric {
    pub const ALL: [ChangeMetric; 3] = [
        ChangeMetric::Growth,
        ChangeMetric::Shrink,
        ChangeMetric::AbsChange,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            ChangeMetric::Growth => "Growth (+)",
            ChangeMetric::Shrink => "Shrink (-)",
            ChangeMetric::AbsChange => "All Changes (±)",
        }
    }

    pub fn unit_label(&self) -> &'static str {
        match self {
            ChangeMetric::Growth => "growth",
            ChangeMetric::Shrink => "freed",
            ChangeMetric::AbsChange => "delta",
        }
    }

    pub fn select_value(&self, delta_bytes: i64) -> u64 {
        match self {
            ChangeMetric::Growth => delta_bytes.max(0) as u64,
            ChangeMetric::Shrink => (-delta_bytes).max(0) as u64,
            ChangeMetric::AbsChange => delta_bytes.unsigned_abs(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffStatus {
    Added,
    Removed,
    Grew,
    Shrank,
    Unchanged,
}

impl DiffStatus {
    pub fn label(&self) -> &'static str {
        match self {
            DiffStatus::Added => "Added",
            DiffStatus::Removed => "Removed",
            DiffStatus::Grew => "Grew",
            DiffStatus::Shrank => "Shrank",
            DiffStatus::Unchanged => "Unchanged",
        }
    }

    pub fn badge(&self) -> &'static str {
        match self {
            DiffStatus::Added => "NEW",
            DiffStatus::Removed => "DEL",
            DiffStatus::Grew => "+UP",
            DiffStatus::Shrank => "-DN",
            DiffStatus::Unchanged => "=",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffEntry {
    pub path: String,
    pub name: String,
    pub kind: NodeKind,
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub delta_bytes: i64,
    pub before_files: u64,
    pub after_files: u64,
    pub delta_files: i64,
    pub status: DiffStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessDiffEntry {
    pub key: String,
    pub before_count: usize,
    pub after_count: usize,
    pub before_cpu_pct: f32,
    pub after_cpu_pct: f32,
    pub delta_cpu_pct: f32,
    pub before_mem_bytes: u64,
    pub after_mem_bytes: u64,
    pub delta_mem_bytes: i64,
    #[serde(default)]
    pub before_network_per_sec: u64,
    #[serde(default)]
    pub after_network_per_sec: u64,
    #[serde(default)]
    pub exe: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    pub status: DiffStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessChange {
    pub before: i64,
    pub after: i64,
    pub delta: i64,
    pub status: DiffStatus,
}

impl ProcessDiffEntry {
    pub fn change(&self, resource: Resource) -> ProcessChange {
        let (before, after) = match resource {
            Resource::Disk => (0, 0),
            Resource::Cpu => (
                cpu_hundredths(self.before_cpu_pct),
                cpu_hundredths(self.after_cpu_pct),
            ),
            Resource::Memory => (self.before_mem_bytes as i64, self.after_mem_bytes as i64),
            Resource::Network => (
                self.before_network_per_sec as i64,
                self.after_network_per_sec as i64,
            ),
        };
        let delta = after - before;
        let status = if self.before_count == 0 {
            DiffStatus::Added
        } else if self.after_count == 0 {
            DiffStatus::Removed
        } else if delta > 0 {
            DiffStatus::Grew
        } else {
            DiffStatus::Shrank
        };
        ProcessChange {
            before,
            after,
            delta,
            status,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotDiff {
    pub before_id: String,
    pub before_label: String,
    pub before_at_ms: i64,
    pub after_id: String,
    pub after_label: String,
    pub after_at_ms: i64,
    pub root_path: String,
    #[serde(default)]
    pub has_disk_diff: bool,
    #[serde(default)]
    pub has_cpu_diff: bool,
    #[serde(default)]
    pub has_memory_diff: bool,
    #[serde(default)]
    pub before_network: Option<NetworkSnapshot>,
    #[serde(default)]
    pub after_network: Option<NetworkSnapshot>,
    pub before_total_bytes: u64,
    pub after_total_bytes: u64,
    pub net_bytes: i64,
    pub growth_bytes: u64,
    pub shrink_bytes: u64,
    pub before_total_files: u64,
    pub after_total_files: u64,
    pub net_files: i64,
    pub before_cpu_pct: Option<f32>,
    pub after_cpu_pct: Option<f32>,
    #[serde(default)]
    pub before_per_core_pct: Vec<f32>,
    #[serde(default)]
    pub after_per_core_pct: Vec<f32>,
    #[serde(default)]
    pub before_load_avg: Option<[f64; 3]>,
    #[serde(default)]
    pub after_load_avg: Option<[f64; 3]>,
    pub before_mem_bytes: Option<u64>,
    pub after_mem_bytes: Option<u64>,
    #[serde(default)]
    pub before_swap_bytes: Option<u64>,
    #[serde(default)]
    pub after_swap_bytes: Option<u64>,
    pub entries: Vec<DiffEntry>,
    pub process_diffs: Vec<ProcessDiffEntry>,
}

impl SnapshotDiff {
    pub fn includes(&self, resource: Resource) -> bool {
        match resource {
            Resource::Disk => self.has_disk_diff,
            Resource::Cpu => self.has_cpu_diff || !self.process_diffs.is_empty(),
            Resource::Memory => self.has_memory_diff || !self.process_diffs.is_empty(),
            Resource::Network => self.before_network.is_some() && self.after_network.is_some(),
        }
    }
}

pub fn diff_disk_trees(before: &DiskTree, after: &DiskTree) -> (Vec<DiffEntry>, u64, u64) {
    let mut entries = Vec::new();
    let before_root = before.find_by_path(&after.root_path).or_else(|| {
        if before.root_path == after.root_path {
            Some(before.root)
        } else {
            None
        }
    });
    let after_root = after.find_by_path(&before.root_path).or_else(|| {
        if before.root_path == after.root_path {
            Some(after.root)
        } else {
            None
        }
    });

    match (before_root, after_root) {
        (Some(b_id), Some(a_id)) if before.root_path == after.root_path => {
            diff_node_pair(before, b_id, after, a_id, &mut entries);
        }
        _ => {
            if let Some(b_id) = before.find_by_path(&after.root_path) {
                diff_node_pair(before, b_id, after, after.root, &mut entries);
            } else if let Some(a_id) = after.find_by_path(&before.root_path) {
                diff_node_pair(before, before.root, after, a_id, &mut entries);
            } else {
                collect_unmatched_atoms(before, before.root, false, &mut entries);
                collect_unmatched_atoms(after, after.root, true, &mut entries);
            }
        }
    }

    let mut growth_bytes = 0u64;
    let mut shrink_bytes = 0u64;
    for e in &entries {
        if e.delta_bytes > 0 {
            growth_bytes = growth_bytes.saturating_add(e.delta_bytes as u64);
        } else if e.delta_bytes < 0 {
            shrink_bytes = shrink_bytes.saturating_add((-e.delta_bytes) as u64);
        }
    }

    entries.sort_by(|a, b| {
        b.delta_bytes
            .unsigned_abs()
            .cmp(&a.delta_bytes.unsigned_abs())
            .then_with(|| a.path.cmp(&b.path))
    });

    (entries, growth_bytes, shrink_bytes)
}

fn diff_node_pair(
    before: &DiskTree,
    b_id: NodeId,
    after: &DiskTree,
    a_id: NodeId,
    out: &mut Vec<DiffEntry>,
) {
    let bn = before.get(b_id);
    let an = after.get(a_id);
    let b_has_children = bn.first_child != NONE;
    let a_has_children = an.first_child != NONE;

    if b_has_children && a_has_children && bn.kind == NodeKind::Dir && an.kind == NodeKind::Dir {
        let b_children = child_name_map(before, b_id);
        let a_children = child_name_map(after, a_id);

        for (name, b_child) in &b_children {
            if let Some(&a_child) = a_children.get(name.as_str()) {
                diff_node_pair(before, *b_child, after, a_child, out);
            } else {
                collect_unmatched_atoms(before, *b_child, false, out);
            }
        }
        for (name, a_child) in &a_children {
            if !b_children.contains_key(name.as_str()) {
                collect_unmatched_atoms(after, *a_child, true, out);
            }
        }
        return;
    }

    let delta_bytes = an.allocated_size as i64 - bn.allocated_size as i64;
    let delta_files = an.file_count as i64 - bn.file_count as i64;
    if delta_bytes == 0 {
        return;
    }

    let status = if delta_bytes > 0 {
        DiffStatus::Grew
    } else {
        DiffStatus::Shrank
    };

    out.push(DiffEntry {
        path: after.full_path(a_id),
        name: an.name.clone(),
        kind: an.kind,
        before_bytes: bn.allocated_size,
        after_bytes: an.allocated_size,
        delta_bytes,
        before_files: bn.file_count,
        after_files: an.file_count,
        delta_files,
        status,
    });
}

fn child_name_map(tree: &DiskTree, parent: NodeId) -> BTreeMap<String, NodeId> {
    let mut map = BTreeMap::new();
    let mut cur = tree.get(parent).first_child;
    while cur != NONE {
        let node = tree.get(cur);
        map.entry(node.name.clone()).or_insert(cur);
        cur = node.next_sibling;
    }
    map
}

fn collect_unmatched_atoms(tree: &DiskTree, id: NodeId, is_added: bool, out: &mut Vec<DiffEntry>) {
    let node = tree.get(id);
    if node.first_child == NONE {
        if node.allocated_size == 0 {
            return;
        }
        let size = node.allocated_size;
        let files = node.file_count;
        out.push(DiffEntry {
            path: tree.full_path(id),
            name: node.name.clone(),
            kind: node.kind,
            before_bytes: if is_added { 0 } else { size },
            after_bytes: if is_added { size } else { 0 },
            delta_bytes: if is_added {
                size as i64
            } else {
                -(size as i64)
            },
            before_files: if is_added { 0 } else { files },
            after_files: if is_added { files } else { 0 },
            delta_files: if is_added {
                files as i64
            } else {
                -(files as i64)
            },
            status: if is_added {
                DiffStatus::Added
            } else {
                DiffStatus::Removed
            },
        });
        return;
    }

    let mut cur = node.first_child;
    while cur != NONE {
        collect_unmatched_atoms(tree, cur, is_added, out);
        cur = tree.get(cur).next_sibling;
    }
}

pub fn diff_processes(
    before: Option<&[ProcessInfo]>,
    after: Option<&[ProcessInfo]>,
) -> Vec<ProcessDiffEntry> {
    #[derive(Default)]
    struct GroupAgg {
        count: usize,
        cpu: f32,
        mem: u64,
        network: u64,
        exe: Option<String>,
        cwd: Option<String>,
    }

    let mut b_groups: BTreeMap<String, GroupAgg> = BTreeMap::new();
    let mut a_groups: BTreeMap<String, GroupAgg> = BTreeMap::new();

    if let Some(procs) = before {
        for p in procs {
            let e = b_groups.entry(p.name.clone()).or_default();
            e.count += 1;
            e.cpu += p.cpu_pct;
            e.mem = e.mem.saturating_add(p.effective_memory_bytes());
            e.network += Resource::Network.used_by(p);
            if e.exe.is_none() {
                e.exe = p.exe.as_deref().map(str::to_owned);
            }
            if e.cwd.is_none() {
                e.cwd = p.cwd.as_deref().map(str::to_owned);
            }
        }
    }
    if let Some(procs) = after {
        for p in procs {
            let e = a_groups.entry(p.name.clone()).or_default();
            e.count += 1;
            e.cpu += p.cpu_pct;
            e.mem = e.mem.saturating_add(p.effective_memory_bytes());
            e.network += Resource::Network.used_by(p);
            if e.exe.is_none() {
                e.exe = p.exe.as_deref().map(str::to_owned);
            }
            if e.cwd.is_none() {
                e.cwd = p.cwd.as_deref().map(str::to_owned);
            }
        }
    }

    let mut keys: Vec<String> = b_groups.keys().chain(a_groups.keys()).cloned().collect();
    keys.sort();
    keys.dedup();

    let mut out = Vec::new();
    for key in keys {
        let b = b_groups.get(&key);
        let a = a_groups.get(&key);
        let bc = b.map_or(0, |g| g.count);
        let bcpu = b.map_or(0.0, |g| g.cpu);
        let bmem = b.map_or(0, |g| g.mem);
        let ac = a.map_or(0, |g| g.count);
        let acpu = a.map_or(0.0, |g| g.cpu);
        let amem = a.map_or(0, |g| g.mem);
        let before_network_per_sec = b.map_or(0, |g| g.network);
        let after_network_per_sec = a.map_or(0, |g| g.network);

        let exe = a
            .and_then(|g| g.exe.clone())
            .or_else(|| b.and_then(|g| g.exe.clone()));
        let cwd = a
            .and_then(|g| g.cwd.clone())
            .or_else(|| b.and_then(|g| g.cwd.clone()));

        let dmem = amem as i64 - bmem as i64;
        let dcpu = acpu - bcpu;
        let status = if bc == 0 && ac > 0 {
            DiffStatus::Added
        } else if ac == 0 && bc > 0 {
            DiffStatus::Removed
        } else if dmem > 0 || (dmem == 0 && dcpu > 0.5) {
            DiffStatus::Grew
        } else if dmem < 0 || (dmem == 0 && dcpu < -0.5) {
            DiffStatus::Shrank
        } else {
            DiffStatus::Unchanged
        };
        if status == DiffStatus::Unchanged
            && dmem.unsigned_abs() < 64 * 1024
            && dcpu.abs() < 0.2
            && before_network_per_sec == after_network_per_sec
        {
            continue;
        }
        out.push(ProcessDiffEntry {
            key,
            before_count: bc,
            after_count: ac,
            before_cpu_pct: bcpu,
            after_cpu_pct: acpu,
            delta_cpu_pct: dcpu,
            before_mem_bytes: bmem,
            after_mem_bytes: amem,
            delta_mem_bytes: dmem,
            before_network_per_sec,
            after_network_per_sec,
            exe,
            cwd,
            status,
        });
    }

    out.sort_by(|a, b| {
        b.delta_mem_bytes
            .unsigned_abs()
            .cmp(&a.delta_mem_bytes.unsigned_abs())
            .then_with(|| {
                b.delta_cpu_pct
                    .abs()
                    .partial_cmp(&a.delta_cpu_pct.abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
    out
}

pub fn diff_snapshots(before: &HostSnapshot, after: &HostSnapshot) -> SnapshotDiff {
    let (has_disk_diff, entries, growth_bytes, shrink_bytes) =
        match (before.disk.as_ref(), after.disk.as_ref()) {
            (Some(b), Some(a)) => {
                let (entries, g, s) = diff_disk_trees(b, a);
                (true, entries, g, s)
            }
            _ => (false, Vec::new(), 0, 0),
        };

    let before_procs = before.telemetry.as_ref().map(|t| t.processes.as_slice());
    let after_procs = after.telemetry.as_ref().map(|t| t.processes.as_slice());
    let process_diffs = diff_processes(before_procs, after_procs);

    let has_cpu_diff = before.meta.includes(Resource::Cpu)
        && after.meta.includes(Resource::Cpu)
        && before.telemetry.is_some()
        && after.telemetry.is_some();
    let has_memory_diff = before.meta.includes(Resource::Memory)
        && after.meta.includes(Resource::Memory)
        && before.telemetry.is_some()
        && after.telemetry.is_some();

    let before_total_bytes = before.disk.as_ref().map_or(0, DiskTree::total_bytes);
    let after_total_bytes = after.disk.as_ref().map_or(0, DiskTree::total_bytes);
    let net_bytes = after_total_bytes as i64 - before_total_bytes as i64;
    let before_total_files = before.disk.as_ref().map_or(0, DiskTree::total_files);
    let after_total_files = after.disk.as_ref().map_or(0, DiskTree::total_files);
    let net_files = after_total_files as i64 - before_total_files as i64;

    SnapshotDiff {
        before_id: before.meta.id.clone(),
        before_label: before.meta.label.clone(),
        before_at_ms: before.meta.created_at_ms,
        after_id: after.meta.id.clone(),
        after_label: after.meta.label.clone(),
        after_at_ms: after.meta.created_at_ms,
        root_path: after
            .disk
            .as_ref()
            .or(before.disk.as_ref())
            .map(|d| d.root_path.clone())
            .unwrap_or_else(|| NO_FOLDER.to_string()),
        has_disk_diff,
        has_cpu_diff,
        has_memory_diff,
        before_network: before.meta.network,
        after_network: after.meta.network,
        before_total_bytes,
        after_total_bytes,
        net_bytes,
        growth_bytes,
        shrink_bytes,
        before_total_files,
        after_total_files,
        net_files,
        before_cpu_pct: before.telemetry.as_ref().map(|t| t.cpu.total_pct),
        after_cpu_pct: after.telemetry.as_ref().map(|t| t.cpu.total_pct),
        before_per_core_pct: before
            .telemetry
            .as_ref()
            .map(|t| t.cpu.per_core_pct.clone())
            .unwrap_or_default(),
        after_per_core_pct: after
            .telemetry
            .as_ref()
            .map(|t| t.cpu.per_core_pct.clone())
            .unwrap_or_default(),
        before_load_avg: before.telemetry.as_ref().map(|t| t.cpu.load_avg),
        after_load_avg: after.telemetry.as_ref().map(|t| t.cpu.load_avg),
        before_mem_bytes: before.telemetry.as_ref().map(|t| t.memory.used_bytes),
        after_mem_bytes: after.telemetry.as_ref().map(|t| t.memory.used_bytes),
        before_swap_bytes: before.telemetry.as_ref().map(|t| t.memory.swap_used),
        after_swap_bytes: after.telemetry.as_ref().map(|t| t.memory.swap_used),
        entries,
        process_diffs,
    }
}

#[derive(Default)]
struct DiffNodeStats {
    before_bytes: u64,
    after_bytes: u64,
    signed_delta: i64,
    metric_bytes: u64,
    file_delta_abs: u64,
    status_hint: Option<DiffStatus>,
}

impl VirtualTree {
    pub fn from_diff(diff: &SnapshotDiff, metric: ChangeMetric, max_depth: usize) -> Self {
        let root_path = normalize_path(&diff.root_path);
        let root_label = if root_path == "/" {
            "/".to_string()
        } else {
            root_path
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("/")
                .to_string()
        };

        let mut nodes = vec![VirtualNode {
            id: 0,
            parent: None,
            children: Vec::new(),
            label: root_label,
            address: root_path.clone(),
            size: 0,
            secondary_metric: 0.0,
            item_count: 0,
            kind: VirtualNodeKind::Directory {
                path: root_path.clone(),
            },
            color_key: root_path.clone(),
            path_hint: Some(root_path.clone()),
            marks: BTreeMap::new(),
        }];

        let mut stats: Vec<DiffNodeStats> = vec![DiffNodeStats::default()];
        let mut path_to_vid: HashMap<String, VirtualNodeId> = HashMap::new();
        path_to_vid.insert(root_path.clone(), 0);

        for entry in &diff.entries {
            let metric_val = metric.select_value(entry.delta_bytes);
            if metric_val == 0 {
                continue;
            }

            let entry_path = normalize_path(&entry.path);
            let rel = if root_path == "/" {
                entry_path.strip_prefix('/').unwrap_or(&entry_path)
            } else if entry_path == root_path {
                ""
            } else {
                entry_path
                    .strip_prefix(&root_path)
                    .and_then(|s| s.strip_prefix('/'))
                    .unwrap_or(entry_path.trim_start_matches('/'))
            };

            let mut cur_vid = 0usize;
            accumulate_stats(&mut stats[0], entry, metric_val);

            let segments: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
            let depth_cap = max_depth.max(1);
            let take_count = segments.len().min(depth_cap);

            let mut cur_path = root_path.clone();
            for (idx, seg) in segments.iter().take(take_count).enumerate() {
                if cur_path == "/" {
                    cur_path = format!("/{seg}");
                } else {
                    cur_path = format!("{cur_path}/{seg}");
                }

                let is_last = idx + 1 == segments.len() || idx + 1 == take_count;
                let vid = if let Some(&existing) = path_to_vid.get(&cur_path) {
                    existing
                } else {
                    let kind = if is_last
                        && idx + 1 == segments.len()
                        && matches!(entry.kind, NodeKind::File)
                    {
                        VirtualNodeKind::File {
                            path: cur_path.clone(),
                        }
                    } else {
                        VirtualNodeKind::Directory {
                            path: cur_path.clone(),
                        }
                    };
                    let vid = nodes.len();
                    nodes.push(VirtualNode {
                        id: vid,
                        parent: Some(cur_vid),
                        children: Vec::new(),
                        label: (*seg).to_string(),
                        address: cur_path.clone(),
                        size: 0,
                        secondary_metric: 0.0,
                        item_count: 0,
                        kind,
                        color_key: cur_path.clone(),
                        path_hint: Some(cur_path.clone()),
                        marks: BTreeMap::new(),
                    });
                    stats.push(DiffNodeStats::default());
                    nodes[cur_vid].children.push(vid);
                    path_to_vid.insert(cur_path.clone(), vid);
                    vid
                };

                accumulate_stats(&mut stats[vid], entry, metric_val);
                if is_last && idx + 1 == segments.len() {
                    stats[vid].status_hint = Some(entry.status);
                }
                cur_vid = vid;
            }
        }

        finalize_diff_virtual_nodes(&mut nodes, &stats);
        Self {
            root: 0,
            nodes,
            unit_label: metric.unit_label().to_string(),
            unit: AmountUnit::Bytes,
        }
    }

    pub fn from_process_diff(
        diff: &SnapshotDiff,
        resource: Resource,
        metric: ChangeMetric,
    ) -> Self {
        let unit = resource.unit();
        let mut nodes = vec![VirtualNode {
            id: 0,
            parent: None,
            children: Vec::new(),
            label: format!("Processes ({})", resource.label()),
            address: format!("proc://{}:diff", resource.label().to_lowercase()),
            size: 0,
            secondary_metric: 0.0,
            item_count: 0,
            kind: VirtualNodeKind::Root,
            color_key: "proc_root".to_string(),
            path_hint: None,
            marks: BTreeMap::new(),
        }];

        let mut total_size = 0u64;
        let mut total_before = 0i64;
        let mut total_after = 0i64;
        let mut total_delta = 0i64;

        for p in &diff.process_diffs {
            let change = p.change(resource);
            let val = metric.select_value(change.delta);

            if val == 0 {
                continue;
            }

            total_size = total_size.saturating_add(val);
            total_before = total_before.saturating_add(change.before);
            total_after = total_after.saturating_add(change.after);
            total_delta = total_delta.saturating_add(change.delta);

            let mut marks = BTreeMap::new();
            marks.insert("before".to_string(), change.before.to_string());
            marks.insert("after".to_string(), change.after.to_string());
            marks.insert("delta".to_string(), change.delta.to_string());
            marks.insert("status".to_string(), change.status.label().to_string());
            marks.insert("unit".to_string(), unit.as_str().to_string());

            let vid = nodes.len();
            nodes.push(VirtualNode {
                id: vid,
                parent: Some(0),
                children: Vec::new(),
                label: p.key.clone(),
                address: format!("proc://{}", p.key),
                size: val,
                secondary_metric: change.delta as f64,
                item_count: p.after_count.max(p.before_count).max(1) as u64,
                kind: VirtualNodeKind::ProcessGroup {
                    name: p.key.clone(),
                },
                color_key: p.key.clone(),
                path_hint: p.exe.clone().or_else(|| p.cwd.clone()),
                marks,
            });
            nodes[0].children.push(vid);
        }

        nodes[0].size = total_size;
        nodes[0].secondary_metric = total_delta as f64;
        nodes[0].item_count = nodes[0].children.len() as u64;
        nodes[0]
            .marks
            .insert("before".to_string(), total_before.max(0).to_string());
        nodes[0]
            .marks
            .insert("after".to_string(), total_after.max(0).to_string());
        nodes[0]
            .marks
            .insert("delta".to_string(), total_delta.to_string());
        nodes[0].marks.insert(
            "status".to_string(),
            if total_delta > 0 {
                DiffStatus::Grew.label()
            } else if total_delta < 0 {
                DiffStatus::Shrank.label()
            } else {
                DiffStatus::Unchanged.label()
            }
            .to_string(),
        );
        nodes[0]
            .marks
            .insert("unit".to_string(), unit.as_str().to_string());

        let sizes: Vec<u64> = nodes.iter().map(|n| n.size).collect();
        nodes[0].children.sort_by(|&a, &b| sizes[b].cmp(&sizes[a]));

        Self {
            root: 0,
            nodes,
            unit_label: format!("{} {}", resource.label(), metric.unit_label()),
            unit,
        }
    }
}

fn accumulate_stats(dst: &mut DiffNodeStats, entry: &DiffEntry, metric_val: u64) {
    dst.before_bytes = dst.before_bytes.saturating_add(entry.before_bytes);
    dst.after_bytes = dst.after_bytes.saturating_add(entry.after_bytes);
    dst.signed_delta = dst.signed_delta.saturating_add(entry.delta_bytes);
    dst.metric_bytes = dst.metric_bytes.saturating_add(metric_val);
    dst.file_delta_abs = dst
        .file_delta_abs
        .saturating_add(entry.delta_files.unsigned_abs().max(1));
}

fn finalize_diff_virtual_nodes(nodes: &mut [VirtualNode], stats: &[DiffNodeStats]) {
    for (vid, node) in nodes.iter_mut().enumerate() {
        let st = &stats[vid];
        node.size = st.metric_bytes;
        node.secondary_metric = st.signed_delta as f64;
        node.item_count = st.file_delta_abs;
        let status = st.status_hint.unwrap_or({
            if st.before_bytes == 0 && st.after_bytes > 0 {
                DiffStatus::Added
            } else if st.after_bytes == 0 && st.before_bytes > 0 {
                DiffStatus::Removed
            } else if st.signed_delta > 0 {
                DiffStatus::Grew
            } else if st.signed_delta < 0 {
                DiffStatus::Shrank
            } else {
                DiffStatus::Unchanged
            }
        });
        node.marks
            .insert("before".to_string(), st.before_bytes.to_string());
        node.marks
            .insert("after".to_string(), st.after_bytes.to_string());
        node.marks
            .insert("delta".to_string(), st.signed_delta.to_string());
        node.marks
            .insert("status".to_string(), status.label().to_string());
    }

    let sizes: Vec<u64> = nodes.iter().map(|n| n.size).collect();
    let labels: Vec<String> = nodes.iter().map(|n| n.label.clone()).collect();
    for node in nodes.iter_mut() {
        node.children.sort_by(|&a, &b| {
            sizes[b]
                .cmp(&sizes[a])
                .then_with(|| labels[a].cmp(&labels[b]))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{CpuSnapshot, DiskVolumeInfo, HostInfo, MemorySnapshot};

    fn make_tree(root_path: &str, files: &[(&[&str], u64)]) -> DiskTree {
        let mut tree = DiskTree::new(root_path);
        for (segs, size) in files {
            let mut parent = tree.root;
            for (i, seg) in segs.iter().enumerate() {
                let is_file = i + 1 == segs.len();
                let mut existing = NONE;
                let mut cur = tree.get(parent).first_child;
                while cur != NONE {
                    if tree.get(cur).name == *seg {
                        existing = cur;
                        break;
                    }
                    cur = tree.get(cur).next_sibling;
                }
                if existing != NONE {
                    parent = existing;
                } else {
                    parent = tree.add_child(
                        parent,
                        (*seg).to_string(),
                        if is_file {
                            NodeKind::File
                        } else {
                            NodeKind::Dir
                        },
                        crate::tree::EntryStats {
                            logical_size: if is_file { *size } else { 0 },
                            allocated_size: if is_file { *size } else { 0 },
                            file_count: if is_file { 1 } else { 0 },
                            mtime: 0,
                        },
                    );
                }
            }
        }
        tree.finalize_sizes();
        tree
    }

    fn make_telemetry(cpu_pct: f32, mem_used: u64, procs: Vec<ProcessInfo>) -> TelemetrySnapshot {
        TelemetrySnapshot {
            timestamp_ms: 1_000,
            host: HostInfo {
                id: HostId::LOCAL,
                label: "Mac".into(),
                hostname: "mac".into(),
                os: "macos".into(),
                arch: "aarch64".into(),
                cpu_brand: "Apple M".into(),
                core_count: 8,
                total_memory: 16 * 1024 * 1024 * 1024,
                boot_id: None,
                is_remote: false,
            },
            cpu: CpuSnapshot {
                total_pct: cpu_pct,
                per_core_pct: vec![cpu_pct; 8],
                load_avg: [1.0, 1.0, 1.0],
            },
            memory: MemorySnapshot {
                total_bytes: 16 * 1024 * 1024 * 1024,
                used_bytes: mem_used,
                available_bytes: 16 * 1024 * 1024 * 1024 - mem_used,
                swap_total: 0,
                swap_used: 0,
                pressure: None,
            },
            volumes: vec![DiskVolumeInfo {
                name: "Macintosh HD".into(),
                mount_point: "/".into(),
                fs_type: "apfs".into(),
                total_bytes: 500,
                available_bytes: 200,
                used_bytes: 300,
            }],
            processes: procs,
            ..Default::default()
        }
    }

    #[test]
    fn test_diff_disk_trees_growth_shrink_added_removed() {
        let before = make_tree(
            "/root",
            &[
                (&["src", "main.rs"], 100),
                (&["target", "old.rlib"], 500),
                (&["logs", "app.log"], 200),
            ],
        );
        let after = make_tree(
            "/root",
            &[
                (&["src", "main.rs"], 100),
                (&["target", "new.rlib"], 900),
                (&["logs", "app.log"], 50),
                (&["cache", "index.bin"], 300),
            ],
        );

        let (entries, growth, shrink) = diff_disk_trees(&before, &after);
        assert_eq!(growth, 900 + 300);
        assert_eq!(shrink, 500 + 150);
        assert!(
            entries
                .iter()
                .any(|e| e.path == "/root/cache/index.bin" && e.status == DiffStatus::Added)
        );
        assert!(
            entries
                .iter()
                .any(|e| e.path == "/root/target/old.rlib" && e.status == DiffStatus::Removed)
        );
        assert!(
            entries
                .iter()
                .any(|e| e.path == "/root/logs/app.log" && e.status == DiffStatus::Shrank)
        );
        assert!(!entries.iter().any(|e| e.path == "/root/src/main.rs"));
    }

    #[test]
    fn test_diff_processes() {
        let before = vec![
            ProcessInfo {
                start_time: None,
                pid: 1,
                ppid: None,
                name: "rust-analyzer".into(),
                exe: None,
                cwd: None,
                cpu_pct: 5.0,
                rss_bytes: 400_000_000,
                disk_bytes_per_sec: None,
                footprint_bytes: None,
                status: "Run".into(),
                user: None,
                network: None,
                serves_app: None,
            },
            ProcessInfo {
                start_time: None,
                pid: 2,
                ppid: None,
                name: "old-daemon".into(),
                exe: None,
                cwd: None,
                cpu_pct: 1.0,
                rss_bytes: 50_000_000,
                disk_bytes_per_sec: None,
                footprint_bytes: None,
                status: "Sleep".into(),
                user: None,
                network: None,
                serves_app: None,
            },
        ];
        let after = vec![
            ProcessInfo {
                start_time: None,
                pid: 1,
                ppid: None,
                name: "rust-analyzer".into(),
                exe: None,
                cwd: None,
                cpu_pct: 25.0,
                rss_bytes: 900_000_000,
                disk_bytes_per_sec: None,
                footprint_bytes: None,
                status: "Run".into(),
                user: None,
                network: None,
                serves_app: None,
            },
            ProcessInfo {
                start_time: None,
                pid: 3,
                ppid: None,
                name: "cargo".into(),
                exe: None,
                cwd: None,
                cpu_pct: 40.0,
                rss_bytes: 200_000_000,
                disk_bytes_per_sec: None,
                footprint_bytes: None,
                status: "Run".into(),
                user: None,
                network: None,
                serves_app: None,
            },
        ];

        let diffs = diff_processes(Some(&before), Some(&after));
        let ra = diffs.iter().find(|p| p.key == "rust-analyzer").unwrap();
        assert_eq!(ra.status, DiffStatus::Grew);
        assert_eq!(ra.delta_mem_bytes, 500_000_000);
        let cargo = diffs.iter().find(|p| p.key == "cargo").unwrap();
        assert_eq!(cargo.status, DiffStatus::Added);
        let old = diffs.iter().find(|p| p.key == "old-daemon").unwrap();
        assert_eq!(old.status, DiffStatus::Removed);
    }

    #[test]
    fn test_virtual_tree_from_diff() {
        let before = make_tree("/root", &[(&["a", "x.bin"], 100), (&["b", "y.bin"], 400)]);
        let after = make_tree(
            "/root",
            &[
                (&["a", "x.bin"], 600),
                (&["b", "y.bin"], 100),
                (&["c", "z.bin"], 250),
            ],
        );
        let snap_a = HostSnapshot::capture(
            HostId::LOCAL,
            "mac",
            "before",
            CaptureData {
                disk: Some(&before),
                telemetry: Some(make_telemetry(10.0, 2_000_000, vec![])),
                telemetry_history: vec![],
            },
            SnapshotScope::all(),
            10_000,
        );
        let snap_b = HostSnapshot::capture(
            HostId::LOCAL,
            "mac",
            "after",
            CaptureData {
                disk: Some(&after),
                telemetry: Some(make_telemetry(35.0, 4_000_000, vec![])),
                telemetry_history: vec![],
            },
            SnapshotScope::all(),
            10_000,
        );
        let diff = diff_snapshots(&snap_a, &snap_b);

        let growth_vt = VirtualTree::from_diff(&diff, ChangeMetric::Growth, 6);
        assert_eq!(growth_vt.nodes[growth_vt.root].size, 750);
        assert_eq!(
            growth_vt.nodes[growth_vt.root]
                .marks
                .get("delta")
                .map(String::as_str),
            Some("750")
        );

        let shrink_vt = VirtualTree::from_diff(&diff, ChangeMetric::Shrink, 6);
        assert_eq!(shrink_vt.nodes[shrink_vt.root].size, 300);
        assert_eq!(
            shrink_vt.nodes[shrink_vt.root]
                .marks
                .get("delta")
                .map(String::as_str),
            Some("-300")
        );

        let abs_vt = VirtualTree::from_diff(&diff, ChangeMetric::AbsChange, 6);
        assert_eq!(abs_vt.nodes[abs_vt.root].size, 1050);
        assert_eq!(
            abs_vt.nodes[abs_vt.root]
                .marks
                .get("delta")
                .map(String::as_str),
            Some("450")
        );
    }

    #[test]
    fn test_telemetry_only_snapshot_and_process_diff_vtree() {
        let p_before = vec![ProcessInfo {
            start_time: None,
            pid: 10,
            ppid: None,
            name: "chrome".into(),
            exe: Some("/Applications/Chrome.app".into()),
            cwd: None,
            cpu_pct: 5.0,
            rss_bytes: 500_000_000,
            disk_bytes_per_sec: None,
            footprint_bytes: None,
            status: "Run".into(),
            user: None,
            network: None,
            serves_app: None,
        }];
        let p_after = vec![ProcessInfo {
            start_time: None,
            pid: 10,
            ppid: None,
            name: "chrome".into(),
            exe: Some("/Applications/Chrome.app".into()),
            cwd: None,
            cpu_pct: 32.5,
            rss_bytes: 1_200_000_000,
            disk_bytes_per_sec: None,
            footprint_bytes: None,
            status: "Run".into(),
            user: None,
            network: None,
            serves_app: None,
        }];

        let s1 = HostSnapshot::capture(
            HostId::LOCAL,
            "mac",
            "idle",
            CaptureData {
                disk: None,
                telemetry: Some(make_telemetry(8.0, 2_000_000_000, p_before)),
                telemetry_history: vec![],
            },
            SnapshotScope::telemetry_only(),
            0,
        );
        let s2 = HostSnapshot::capture(
            HostId::LOCAL,
            "mac",
            "load",
            CaptureData {
                disk: None,
                telemetry: Some(make_telemetry(45.0, 3_500_000_000, p_after)),
                telemetry_history: vec![],
            },
            SnapshotScope::telemetry_only(),
            0,
        );
        assert!(!s1.meta.includes(Resource::Disk));
        assert!(s1.meta.includes(Resource::Cpu));
        assert!(s1.meta.includes(Resource::Memory));

        let diff = diff_snapshots(&s1, &s2);
        assert!(!diff.has_disk_diff);
        assert!(diff.has_cpu_diff);
        assert!(diff.has_memory_diff);

        let mem_vt = VirtualTree::from_process_diff(&diff, Resource::Memory, ChangeMetric::Growth);
        assert_eq!(mem_vt.nodes[0].size, 700_000_000);
        assert_eq!(mem_vt.unit, AmountUnit::Bytes);

        let cpu_vt = VirtualTree::from_process_diff(&diff, Resource::Cpu, ChangeMetric::Growth);
        assert_eq!(cpu_vt.nodes[0].size, 2750);
        assert_eq!(cpu_vt.unit, AmountUnit::CpuHundredths);
    }
}

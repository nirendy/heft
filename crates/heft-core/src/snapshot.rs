use crate::HostId;
pub struct CaptureData<'a> {
    pub disk: Option<&'a DiskTree>,
    pub telemetry: Option<TelemetrySnapshot>,
    pub telemetry_history: Vec<TelemetrySnapshot>,
}
use crate::format::normalize_path;
use crate::resources::{ProcessInfo, TelemetrySnapshot};
use crate::tree::{
    DiskTree, NONE, NodeId, NodeKind, VirtualNode, VirtualNodeId, VirtualNodeKind, VirtualTree,
};
use chrono::{TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotScope {
    pub has_disk: bool,
    pub has_cpu: bool,
    pub has_memory: bool,
}

impl Default for SnapshotScope {
    fn default() -> Self {
        Self::all()
    }
}

impl SnapshotScope {
    pub const fn all() -> Self {
        Self {
            has_disk: true,
            has_cpu: true,
            has_memory: true,
        }
    }

    pub const fn disk_only() -> Self {
        Self {
            has_disk: true,
            has_cpu: false,
            has_memory: false,
        }
    }

    pub const fn telemetry_only() -> Self {
        Self {
            has_disk: false,
            has_cpu: true,
            has_memory: true,
        }
    }

    pub const fn from_parts(has_disk: bool, has_cpu: bool, has_memory: bool) -> Self {
        Self {
            has_disk,
            has_cpu,
            has_memory,
        }
    }

    pub const fn is_empty(&self) -> bool {
        !self.has_disk && !self.has_cpu && !self.has_memory
    }

    pub fn badges(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.has_disk {
            out.push("Disk");
        }
        if self.has_cpu {
            out.push("CPU");
        }
        if self.has_memory {
            out.push("RAM");
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChangeResource {
    #[default]
    Disk,
    Cpu,
    Memory,
}

impl ChangeResource {
    pub const fn scope(self) -> SnapshotScope {
        match self {
            Self::Disk => SnapshotScope::disk_only(),
            Self::Cpu => SnapshotScope::from_parts(false, true, false),
            Self::Memory => SnapshotScope::from_parts(false, false, true),
        }
    }

    pub const ALL: [ChangeResource; 3] = [
        ChangeResource::Disk,
        ChangeResource::Cpu,
        ChangeResource::Memory,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            ChangeResource::Disk => "Disk",
            ChangeResource::Cpu => "CPU",
            ChangeResource::Memory => "Memory",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Retention {
    StopSaving,
    OldestUnpinned,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct SnapshotBudget {
    pub limit_mib: u64,
    pub retention: Retention,
}

impl Default for SnapshotBudget {
    fn default() -> Self {
        Self {
            limit_mib: 512,
            retention: Retention::StopSaving,
        }
    }
}

impl SnapshotBudget {
    pub fn bytes(&self) -> u64 {
        self.limit_mib.saturating_mul(1024 * 1024)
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
    pub pinned: bool,
}

impl SnapshotMeta {
    pub fn includes(&self, resource: ChangeResource) -> bool {
        match resource {
            ChangeResource::Disk => self.includes_disk(),
            ChangeResource::Cpu => self.includes_cpu(),
            ChangeResource::Memory => self.includes_memory(),
        }
    }

    pub fn includes_disk(&self) -> bool {
        self.has_disk || self.node_count > 0
    }

    pub fn includes_cpu(&self) -> bool {
        self.has_cpu || self.cpu_pct.is_some()
    }

    pub fn includes_memory(&self) -> bool {
        self.has_memory || self.mem_used_bytes.is_some()
    }

    pub fn scope(&self) -> SnapshotScope {
        SnapshotScope::from_parts(
            self.includes_disk(),
            self.includes_cpu(),
            self.includes_memory(),
        )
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

        let disk_tree = if scope.has_disk {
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

        let want_telemetry = scope.has_cpu || scope.has_memory;
        let telemetry = if want_telemetry { telemetry } else { None };
        if !want_telemetry {
            telemetry_history.clear();
        } else if telemetry_history.len() > 60 {
            let drain = telemetry_history.len() - 60;
            telemetry_history.drain(..drain);
        }

        let has_disk = disk_tree.is_some();
        let has_cpu = scope.has_cpu && telemetry.is_some();
        let has_memory = scope.has_memory && telemetry.is_some();

        let root_path = disk_tree
            .as_ref()
            .map(|d| {
                if d.root_path.is_empty() {
                    "/".to_string()
                } else {
                    d.root_path.clone()
                }
            })
            .unwrap_or_else(|| "(CPU / Memory)".to_string());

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

        let effective_scope = SnapshotScope::from_parts(has_disk, has_cpu, has_memory);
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
            process_count,
            cpu_pct,
            mem_used_bytes,
            mem_total_bytes,
            swap_used_bytes,
            load_avg,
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

    pub fn select_f64(&self, delta: f64) -> f64 {
        match self {
            ChangeMetric::Growth => delta.max(0.0),
            ChangeMetric::Shrink => (-delta).max(0.0),
            ChangeMetric::AbsChange => delta.abs(),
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
    pub exe: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    pub status: DiffStatus,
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
    pub limited_detail: bool,
    #[serde(default)]
    pub has_cpu_diff: bool,
    #[serde(default)]
    pub has_memory_diff: bool,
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

pub fn diff_disk_trees(before: &DiskTree, after: &DiskTree) -> (Vec<DiffEntry>, u64, u64) {
    let changes = compare_disk(before, after, &|| false).expect("uninterrupted");
    (changes.entries, changes.growth, changes.shrink)
}

#[derive(Default)]
struct DiskChanges {
    entries: Vec<DiffEntry>,
    growth: u64,
    shrink: u64,
    limited: bool,
}

fn compare_disk(
    before: &DiskTree,
    after: &DiskTree,
    cancelled: &dyn Fn() -> bool,
) -> Option<DiskChanges> {
    let mut changes = DiskChanges::default();
    let mut walk = DiskWalk {
        before,
        after,
        changes: &mut changes,
        cancelled,
    };
    if let Some(id) = before.find_by_path(&after.root_path) {
        walk.compare(id, after.root)?;
    } else if let Some(id) = after.find_by_path(&before.root_path) {
        walk.compare(before.root, id)?;
    } else {
        walk.unmatched(before, before.root, false)?;
        walk.unmatched(after, after.root, true)?;
    }
    if cancelled() {
        return None;
    }
    changes.entries.sort_unstable_by(|a, b| {
        b.delta_bytes
            .unsigned_abs()
            .cmp(&a.delta_bytes.unsigned_abs())
            .then_with(|| a.path.cmp(&b.path))
    });
    Some(changes)
}

struct DiskWalk<'a> {
    before: &'a DiskTree,
    after: &'a DiskTree,
    changes: &'a mut DiskChanges,
    cancelled: &'a dyn Fn() -> bool,
}

#[derive(Default, Clone, Copy)]
struct Totals {
    bytes: u64,
    files: u64,
}

impl From<&crate::tree::DiskNode> for Totals {
    fn from(node: &crate::tree::DiskNode) -> Self {
        Self {
            bytes: node.allocated_size,
            files: node.file_count,
        }
    }
}

impl DiskWalk<'_> {
    fn compare(&mut self, left: NodeId, right: NodeId) -> Option<()> {
        if (self.cancelled)() {
            return None;
        }
        let before = self.before.get(left);
        let after = self.after.get(right);
        let mut old = Totals::from(before);
        let mut new = Totals::from(after);
        if !directory(before.kind) || !directory(after.kind) {
            self.record(self.after, right, old, new, None);
            return Some(());
        }
        if opaque(before) || opaque(after) {
            self.changes.limited = true;
            self.record(self.after, right, old, new, None);
            return Some(());
        }
        let mut named = HashMap::new();
        let mut limited = false;
        let mut id = before.first_child;
        while id != NONE {
            if (self.cancelled)() {
                return None;
            }
            let child = self.before.get(id);
            if child.kind == NodeKind::SmallFiles {
                limited = true;
            } else {
                named.insert(child.name.as_str(), id);
            }
            id = child.next_sibling;
        }
        let mut added = Vec::new();
        id = after.first_child;
        while id != NONE {
            if (self.cancelled)() {
                return None;
            }
            let child = self.after.get(id);
            if child.kind == NodeKind::SmallFiles {
                limited = true;
            } else if let Some(prev) = named.remove(child.name.as_str()) {
                self.compare(prev, id)?;
                let prior = self.before.get(prev);
                old.bytes = old.bytes.saturating_sub(prior.allocated_size);
                old.files = old.files.saturating_sub(prior.file_count);
                new.bytes = new.bytes.saturating_sub(child.allocated_size);
                new.files = new.files.saturating_sub(child.file_count);
            } else if !limited {
                added.push(id);
            }
            id = child.next_sibling;
        }
        if limited {
            self.changes.limited = true;
            self.record(self.after, right, old, new, None);
        } else {
            for id in named.into_values() {
                self.unmatched(self.before, id, false)?;
            }
            for id in added {
                self.unmatched(self.after, id, true)?;
            }
        }
        Some(())
    }

    fn unmatched(&mut self, tree: &DiskTree, id: NodeId, added: bool) -> Option<()> {
        if (self.cancelled)() {
            return None;
        }
        let node = tree.get(id);
        let mut child = node.first_child;
        if child == NONE {
            self.changes.limited |= opaque(node) || node.kind == NodeKind::SmallFiles;
            let total = Totals::from(node);
            let empty = Totals::default();
            let (old, new) = if added {
                (empty, total)
            } else {
                (total, empty)
            };
            self.record(
                tree,
                id,
                old,
                new,
                Some(if added {
                    DiffStatus::Added
                } else {
                    DiffStatus::Removed
                }),
            );
        }
        while child != NONE {
            self.unmatched(tree, child, added)?;
            child = tree.get(child).next_sibling;
        }
        Some(())
    }

    fn record(
        &mut self,
        tree: &DiskTree,
        id: NodeId,
        old: Totals,
        new: Totals,
        operation: Option<DiffStatus>,
    ) {
        if old.bytes == new.bytes {
            return;
        }
        let node = tree.get(id);
        let delta_bytes = new.bytes as i64 - old.bytes as i64;
        let status = if delta_bytes > 0 {
            self.changes.growth += delta_bytes as u64;
            DiffStatus::Grew
        } else {
            self.changes.shrink += delta_bytes.unsigned_abs();
            DiffStatus::Shrank
        };
        self.changes.entries.push(DiffEntry {
            path: tree.full_path(id),
            name: node.name.clone(),
            kind: if operation.is_none() && directory(node.kind) {
                NodeKind::SmallFiles
            } else {
                node.kind
            },
            before_bytes: old.bytes,
            after_bytes: new.bytes,
            delta_bytes,
            before_files: old.files,
            after_files: new.files,
            delta_files: new.files as i64 - old.files as i64,
            status: operation.unwrap_or(status),
        });
    }
}

fn directory(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Dir | NodeKind::Mount)
}
fn opaque(node: &crate::tree::DiskNode) -> bool {
    directory(node.kind)
        && node.first_child == NONE
        && (node.file_count != 0 || node.allocated_size != 0)
}

pub fn diff_processes(
    before: Option<&[ProcessInfo]>,
    after: Option<&[ProcessInfo]>,
) -> Vec<ProcessDiffEntry> {
    process_changes(before, after, true, true)
}

fn process_changes(
    before: Option<&[ProcessInfo]>,
    after: Option<&[ProcessInfo]>,
    cpu: bool,
    memory: bool,
) -> Vec<ProcessDiffEntry> {
    #[derive(Default)]
    struct GroupAgg {
        count: usize,
        cpu: f32,
        mem: u64,
        exe: Option<String>,
        cwd: Option<String>,
    }

    let mut b_groups: BTreeMap<String, GroupAgg> = BTreeMap::new();
    let mut a_groups: BTreeMap<String, GroupAgg> = BTreeMap::new();

    if let Some(procs) = before {
        for p in procs {
            let e = b_groups.entry(p.name.clone()).or_default();
            e.count += 1;
            if cpu {
                e.cpu += p.cpu_pct;
            }
            if memory {
                e.mem = e.mem.saturating_add(p.effective_memory_bytes());
            }
            if e.exe.is_none() {
                e.exe = p.exe.clone();
            }
            if e.cwd.is_none() {
                e.cwd = p.cwd.clone();
            }
        }
    }
    if let Some(procs) = after {
        for p in procs {
            let e = a_groups.entry(p.name.clone()).or_default();
            e.count += 1;
            if cpu {
                e.cpu += p.cpu_pct;
            }
            if memory {
                e.mem = e.mem.saturating_add(p.effective_memory_bytes());
            }
            if e.exe.is_none() {
                e.exe = p.exe.clone();
            }
            if e.cwd.is_none() {
                e.cwd = p.cwd.clone();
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
        if status == DiffStatus::Unchanged && dmem.unsigned_abs() < 64 * 1024 && dcpu.abs() < 0.2 {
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
    compare_evidence(before, ComparisonTarget::Saved(after), None, &|| false)
        .expect("uninterrupted")
}

pub enum ComparisonTarget<'a> {
    Saved(&'a HostSnapshot),
    LiveDisk {
        tree: &'a DiskTree,
        label: &'a str,
    },
    LiveSample {
        sample: &'a TelemetrySnapshot,
        label: &'a str,
    },
}

pub fn compare_evidence(
    before: &HostSnapshot,
    target: ComparisonTarget<'_>,
    resource: Option<ChangeResource>,
    cancelled: &dyn Fn() -> bool,
) -> Option<SnapshotDiff> {
    let (id, label, time, target_disk, sample, scope) = match target {
        ComparisonTarget::Saved(s) => (
            s.meta.id.as_str(),
            s.meta.label.as_str(),
            s.meta.created_at_ms,
            s.disk.as_ref(),
            s.telemetry.as_ref(),
            s.meta.scope(),
        ),
        ComparisonTarget::LiveDisk { tree, label } => (
            "live",
            label,
            Utc::now().timestamp_millis(),
            Some(tree),
            None,
            SnapshotScope::disk_only(),
        ),
        ComparisonTarget::LiveSample { sample, label } => (
            "live",
            label,
            sample.timestamp_ms,
            None,
            Some(sample),
            SnapshotScope::telemetry_only(),
        ),
    };
    let disk = resource.is_none_or(|r| r == ChangeResource::Disk);
    let before_disk = before.disk.as_ref().filter(|_| disk);
    let after_disk = target_disk.filter(|_| disk);
    let has_disk_diff = before_disk.is_some() && after_disk.is_some();
    let DiskChanges {
        entries,
        growth: growth_bytes,
        shrink: shrink_bytes,
        limited: limited_detail,
    } = match (before_disk, after_disk) {
        (Some(b), Some(a)) => compare_disk(b, a, cancelled)?,
        _ => DiskChanges::default(),
    };
    let has_cpu_diff = resource.is_none_or(|r| r == ChangeResource::Cpu)
        && before.meta.includes_cpu()
        && scope.has_cpu
        && before.telemetry.is_some()
        && sample.is_some();
    let has_memory_diff = resource.is_none_or(|r| r == ChangeResource::Memory)
        && before.meta.includes_memory()
        && scope.has_memory
        && before.telemetry.is_some()
        && sample.is_some();

    let process_diffs = if has_cpu_diff || has_memory_diff {
        process_changes(
            before.telemetry.as_ref().map(|t| t.processes.as_slice()),
            sample.map(|t| t.processes.as_slice()),
            has_cpu_diff,
            has_memory_diff,
        )
    } else {
        Vec::new()
    };
    let before_disk = before_disk.filter(|_| has_disk_diff);
    let after_disk = after_disk.filter(|_| has_disk_diff);
    let before_total_bytes = before_disk.map_or(0, DiskTree::total_bytes);
    let after_total_bytes = after_disk.map_or(0, DiskTree::total_bytes);
    let net_bytes = after_total_bytes as i64 - before_total_bytes as i64;
    let before_total_files = before_disk.map_or(0, DiskTree::total_files);
    let after_total_files = after_disk.map_or(0, DiskTree::total_files);
    let net_files = after_total_files as i64 - before_total_files as i64;

    let before_cpu = before.telemetry.as_ref().filter(|_| has_cpu_diff);
    let after_cpu = sample.filter(|_| has_cpu_diff);
    let before_memory = before.telemetry.as_ref().filter(|_| has_memory_diff);
    let after_memory = sample.filter(|_| has_memory_diff);
    Some(SnapshotDiff {
        before_id: before.meta.id.clone(),
        before_label: before.meta.label.clone(),
        before_at_ms: before.meta.created_at_ms,
        after_id: id.to_owned(),
        after_label: label.to_owned(),
        after_at_ms: time,
        root_path: after_disk
            .or(before_disk)
            .map(|d| d.root_path.clone())
            .unwrap_or_else(|| "(CPU / Memory)".to_string()),
        has_disk_diff,
        limited_detail,
        has_cpu_diff,
        has_memory_diff,
        before_total_bytes,
        after_total_bytes,
        net_bytes,
        growth_bytes,
        shrink_bytes,
        before_total_files,
        after_total_files,
        net_files,
        before_cpu_pct: before_cpu.map(|t| t.cpu.total_pct),
        after_cpu_pct: after_cpu.map(|t| t.cpu.total_pct),
        before_per_core_pct: before_cpu
            .map(|t| t.cpu.per_core_pct.clone())
            .unwrap_or_default(),
        after_per_core_pct: after_cpu
            .map(|t| t.cpu.per_core_pct.clone())
            .unwrap_or_default(),
        before_load_avg: before_cpu.map(|t| t.cpu.load_avg),
        after_load_avg: after_cpu.map(|t| t.cpu.load_avg),
        before_mem_bytes: before_memory.map(|t| t.memory.used_bytes),
        after_mem_bytes: after_memory.map(|t| t.memory.used_bytes),
        before_swap_bytes: before_memory.map(|t| t.memory.swap_used),
        after_swap_bytes: after_memory.map(|t| t.memory.swap_used),
        entries,
        process_diffs,
    })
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
        Self::project_changes(diff, metric, max_depth, &|| false).expect("uninterrupted")
    }

    pub fn project_changes(
        diff: &SnapshotDiff,
        metric: ChangeMetric,
        max_depth: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Self> {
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
            has_more_children: false,
        }];

        let mut stats: Vec<DiffNodeStats> = vec![DiffNodeStats::default()];
        let mut path_to_vid: HashMap<String, VirtualNodeId> = HashMap::new();
        path_to_vid.insert(root_path.clone(), 0);

        for entry in &diff.entries {
            if cancelled() {
                return None;
            }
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
                        has_more_children: false,
                    });
                    stats.push(DiffNodeStats::default());
                    nodes[cur_vid].children.push(vid);
                    path_to_vid.insert(cur_path.clone(), vid);
                    vid
                };

                accumulate_stats(&mut stats[vid], entry, metric_val);
                if is_last && idx + 1 == segments.len() && entry.kind != NodeKind::SmallFiles {
                    stats[vid].status_hint = Some(entry.status);
                }
                cur_vid = vid;
            }
            if entry.kind == NodeKind::SmallFiles && take_count == segments.len() {
                let id = nodes.len();
                nodes[cur_vid].children.push(id);
                nodes.push(VirtualNode {
                    id,
                    parent: Some(cur_vid),
                    children: Vec::new(),
                    label: format!("∑ {}", entry.name),
                    address: format!("aggregate://{}", entry.path),
                    size: 0,
                    secondary_metric: 0.0,
                    item_count: 0,
                    kind: VirtualNodeKind::OtherFiles,
                    color_key: entry.path.clone(),
                    path_hint: None,
                    marks: BTreeMap::new(),
                    has_more_children: false,
                });
                let mut group = DiffNodeStats {
                    status_hint: Some(entry.status),
                    ..Default::default()
                };
                accumulate_stats(&mut group, entry, metric_val);
                stats.push(group);
            }
        }
        if cancelled() {
            return None;
        }
        finalize_diff_virtual_nodes(&mut nodes, &stats);
        Some(Self {
            root: 0,
            nodes,
            unit_label: metric.unit_label().to_string(),
            is_byte_unit: true,
        })
    }

    pub fn from_process_diff(
        diff: &SnapshotDiff,
        resource: ChangeResource,
        metric: ChangeMetric,
    ) -> Self {
        let is_mem = matches!(resource, ChangeResource::Memory);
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
            has_more_children: false,
        }];

        let mut total_size = 0u64;
        let mut total_before = 0i64;
        let mut total_after = 0i64;
        let mut total_delta = 0i64;

        for p in &diff.process_diffs {
            let (val, before_raw, after_raw, delta_raw, proc_status) = if is_mem {
                let d = p.delta_mem_bytes;
                let v = metric.select_value(d);
                let st = if p.before_count == 0 {
                    DiffStatus::Added
                } else if p.after_count == 0 {
                    DiffStatus::Removed
                } else if d > 0 {
                    DiffStatus::Grew
                } else {
                    DiffStatus::Shrank
                };
                (
                    v,
                    p.before_mem_bytes as i64,
                    p.after_mem_bytes as i64,
                    d,
                    st,
                )
            } else {
                let dc = p.delta_cpu_pct as f64;
                let v = (metric.select_f64(dc) * 100.0).round() as u64;
                let b_scaled = (p.before_cpu_pct as f64 * 100.0).round() as i64;
                let a_scaled = (p.after_cpu_pct as f64 * 100.0).round() as i64;
                let d_scaled = (dc * 100.0).round() as i64;
                let st = if p.before_count == 0 {
                    DiffStatus::Added
                } else if p.after_count == 0 {
                    DiffStatus::Removed
                } else if dc > 0.0 {
                    DiffStatus::Grew
                } else {
                    DiffStatus::Shrank
                };
                (v, b_scaled, a_scaled, d_scaled, st)
            };

            if val == 0 {
                continue;
            }

            total_size = total_size.saturating_add(val);
            total_before = total_before.saturating_add(before_raw);
            total_after = total_after.saturating_add(after_raw);
            total_delta = total_delta.saturating_add(delta_raw);

            let mut marks = BTreeMap::new();
            marks.insert("before".to_string(), before_raw.to_string());
            marks.insert("after".to_string(), after_raw.to_string());
            marks.insert("delta".to_string(), delta_raw.to_string());
            marks.insert("status".to_string(), proc_status.label().to_string());
            if !is_mem {
                marks.insert("unit".to_string(), "milli_pct".to_string());
            }

            let vid = nodes.len();
            nodes.push(VirtualNode {
                id: vid,
                parent: Some(0),
                children: Vec::new(),
                label: p.key.clone(),
                address: format!("proc://{}", p.key),
                size: val,
                secondary_metric: delta_raw as f64,
                item_count: p.after_count.max(p.before_count).max(1) as u64,
                kind: VirtualNodeKind::ProcessGroup {
                    name: p.key.clone(),
                },
                color_key: p.key.clone(),
                path_hint: p.exe.clone().or_else(|| p.cwd.clone()),
                marks,
                has_more_children: false,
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
        if !is_mem {
            nodes[0]
                .marks
                .insert("unit".to_string(), "milli_pct".to_string());
        }

        let sizes: Vec<u64> = nodes.iter().map(|n| n.size).collect();
        nodes[0].children.sort_by(|&a, &b| sizes[b].cmp(&sizes[a]));

        Self {
            root: 0,
            nodes,
            unit_label: if is_mem {
                format!("RAM {}", metric.unit_label())
            } else {
                format!("CPU% {}", metric.unit_label())
            },
            is_byte_unit: is_mem,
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

        let mut full = DiskTree::new("/root");
        for i in 0..70 {
            full.add_child(
                full.root,
                format!("item-{i}"),
                NodeKind::File,
                crate::tree::EntryStats {
                    logical_size: 10,
                    allocated_size: 10,
                    file_count: 1,
                    mtime: 0,
                },
            );
        }
        full.finalize_sizes();
        let compact = full.compact(64);
        for (left, right) in [(&compact, &full), (&full, &compact)] {
            let DiskChanges {
                entries: changes,
                growth: up,
                shrink: down,
                limited,
            } = compare_disk(left, right, &|| false).unwrap();
            assert!(limited);
            assert_eq!((changes.len(), up, down), (0, 0, 0));
        }
        let deep = make_tree("/root", &[(&["a", "b", "c", "d"], 100)]);
        let shallow = deep.compact(2);
        let partial = compare_disk(&shallow, &deep, &|| false).unwrap();
        assert!(partial.limited && partial.entries.is_empty());
        let hidden = full.find_by_path("/root/item-9").unwrap();
        full.get_mut(hidden).allocated_size = 30;
        full.finalize_sizes();
        let shifted = full.compact(64);
        for right in [&full, &shifted] {
            let result = compare_disk(&compact, right, &|| false).unwrap();
            assert_eq!(
                (result.entries.len(), result.growth, result.shrink),
                (1, 20, 0)
            );
            assert_eq!(result.entries[0].kind, NodeKind::SmallFiles);
            assert_eq!(result.entries[0].status, DiffStatus::Grew);
        }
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
                footprint_bytes: None,
                status: "Run".into(),
                user: None,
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
                footprint_bytes: None,
                status: "Sleep".into(),
                user: None,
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
                footprint_bytes: None,
                status: "Run".into(),
                user: None,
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
                footprint_bytes: None,
                status: "Run".into(),
                user: None,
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
            footprint_bytes: None,
            status: "Run".into(),
            user: None,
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
            footprint_bytes: None,
            status: "Run".into(),
            user: None,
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
        assert!(!s1.meta.includes_disk());
        assert!(s1.meta.includes_cpu());
        assert!(s1.meta.includes_memory());

        let diff = diff_snapshots(&s1, &s2);
        assert!(!diff.has_disk_diff);
        assert!(diff.has_cpu_diff);
        assert!(diff.has_memory_diff);

        let mem_vt =
            VirtualTree::from_process_diff(&diff, ChangeResource::Memory, ChangeMetric::Growth);
        assert_eq!(mem_vt.nodes[0].size, 700_000_000);
        assert!(mem_vt.is_byte_unit);

        let cpu_vt =
            VirtualTree::from_process_diff(&diff, ChangeResource::Cpu, ChangeMetric::Growth);
        assert_eq!(cpu_vt.nodes[0].size, 2750);
        assert!(!cpu_vt.is_byte_unit);
    }
}

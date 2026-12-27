use heft_core::snapshot::SnapshotMeta;
use heft_core::{HostId, Resource};
use heft_scanner::SnapshotStore;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const DAY: i64 = 24 * 3_600_000;
const MIB: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SavedKind {
    DiskScan,
    Activity,
}

impl SavedKind {
    pub const ALL: [Self; 2] = [Self::DiskScan, Self::Activity];

    pub fn of(meta: &SnapshotMeta) -> Self {
        if meta.includes(Resource::Disk) {
            Self::DiskScan
        } else {
            Self::Activity
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    #[default]
    Everything,
    FewerWithAge,
    Month,
    ThreeMonths,
    Year,
}

impl Keep {
    pub const ALL: [Self; 5] = [
        Self::Everything,
        Self::FewerWithAge,
        Self::Year,
        Self::ThreeMonths,
        Self::Month,
    ];

    fn longest_age(self) -> Option<i64> {
        match self {
            Self::Everything | Self::FewerWithAge => None,
            Self::Month => Some(30 * DAY),
            Self::ThreeMonths => Some(90 * DAY),
            Self::Year => Some(365 * DAY),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageRule {
    pub keep: Keep,
    pub limit_mib: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageRules {
    pub disk_scans: StorageRule,
    pub activity: StorageRule,
}

impl StorageRules {
    pub fn of(&self, kind: SavedKind) -> StorageRule {
        match kind {
            SavedKind::DiskScan => self.disk_scans,
            SavedKind::Activity => self.activity,
        }
    }

    pub fn set(&mut self, kind: SavedKind, rule: StorageRule) {
        match kind {
            SavedKind::DiskScan => self.disk_scans = rule,
            SavedKind::Activity => self.activity = rule,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Saved {
    pub meta: SnapshotMeta,
    pub bytes: u64,
}

type Place<'a> = (&'a HostId, &'a str);

impl Saved {
    fn place(&self) -> Place<'_> {
        (&self.meta.host_id, &self.meta.root_path)
    }
}

impl StorageRule {
    pub fn limit_bytes(&self) -> Option<u64> {
        self.limit_mib.map(|mib| mib.saturating_mul(MIB))
    }

    pub fn surplus<'a>(&self, saved: &[&'a Saved], now_ms: i64) -> Vec<&'a Saved> {
        let mut oldest_first = saved.to_vec();
        oldest_first.sort_by_key(|item| item.meta.created_at_ms);
        let mut places = HashSet::new();
        let latest: HashSet<&str> = oldest_first
            .iter()
            .rev()
            .filter(|item| places.insert(item.place()))
            .map(|item| item.meta.id.as_str())
            .collect();
        let stays = |item: &Saved| item.meta.pinned || latest.contains(item.meta.id.as_str());

        let mut periods = HashSet::new();
        let (mut surplus, kept): (Vec<_>, Vec<_>) = oldest_first.into_iter().partition(|item| {
            let is_first_of_period = period(item.meta.created_at_ms, now_ms)
                .is_none_or(|period| periods.insert((item.place(), period)));
            let age = now_ms - item.meta.created_at_ms;
            let is_too_old = self.keep.longest_age().is_some_and(|longest| age > longest);
            let is_crowded = self.keep == Keep::FewerWithAge && !is_first_of_period;
            (is_too_old || is_crowded) && !stays(item)
        });

        if let Some(limit) = self.limit_bytes() {
            let mut total: u64 = kept.iter().map(|item| item.bytes).sum();
            for item in kept {
                if total <= limit {
                    break;
                }
                if !stays(item) {
                    total -= item.bytes;
                    surplus.push(item);
                }
            }
        }
        surplus
    }
}

fn period(at_ms: i64, now_ms: i64) -> Option<(i64, i64)> {
    let length = match now_ms - at_ms {
        age if age <= 7 * DAY => return None,
        age if age <= 30 * DAY => DAY,
        age if age <= 365 * DAY => 7 * DAY,
        _ => 30 * DAY,
    };
    Some((length, at_ms.div_euclid(length)))
}

#[derive(Debug, Clone, Default)]
pub struct StorageUse {
    pub saved: Vec<Saved>,
    pub saved_folder: PathBuf,
    pub free_space_history: u64,
    pub other_folder: PathBuf,
    pub other: Vec<(String, u64)>,
}

impl StorageUse {
    pub fn measure(
        snapshots_dir: &Path,
        history_file: &Path,
        other_folder: PathBuf,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            saved: read_saved(&SnapshotStore::at(snapshots_dir)?)?,
            saved_folder: snapshots_dir.to_path_buf(),
            free_space_history: size_below(history_file, &[]),
            other: sizes_in(&other_folder, &[snapshots_dir, history_file]),
            other_folder,
        })
    }

    pub fn of(&self, kind: SavedKind) -> Vec<&Saved> {
        let of_kind = |item: &&Saved| SavedKind::of(&item.meta) == kind;
        self.saved.iter().filter(of_kind).collect()
    }
}

fn read_saved(store: &SnapshotStore) -> anyhow::Result<Vec<Saved>> {
    let list = store.list(None)?.into_iter();
    Ok(list
        .map(|meta| Saved {
            bytes: store.size_of(&meta.id),
            meta,
        })
        .collect())
}

fn sizes_in(folder: &Path, apart: &[&Path]) -> Vec<(String, u64)> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut sizes: Vec<_> = entries
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name, size_below(&entry.path(), apart))
        })
        .filter(|(_, bytes)| *bytes > 0)
        .collect();
    sizes.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
    sizes
}

fn size_below(path: &Path, apart: &[&Path]) -> u64 {
    if apart.contains(&path) {
        return 0;
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => sizes_in(path, apart).iter().map(|(_, bytes)| bytes).sum(),
        Ok(meta) => meta.len(),
        Err(_) => 0,
    }
}

pub(crate) fn tidy(
    store: &SnapshotStore,
    rules: &StorageRules,
    now_ms: i64,
) -> anyhow::Result<Vec<String>> {
    let saved = read_saved(store)?;
    let mut removed = Vec::new();
    for kind in SavedKind::ALL {
        let of_kind: Vec<_> = saved
            .iter()
            .filter(|item| SavedKind::of(&item.meta) == kind)
            .collect();
        for item in rules.of(kind).surplus(&of_kind, now_ms) {
            store.delete(&item.meta.id)?;
            removed.push(item.meta.id.clone());
        }
    }
    Ok(removed)
}

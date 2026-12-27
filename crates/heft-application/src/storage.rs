use crate::activity::ActivityUse;
use crate::free_space::FreeSpaceUse;
use heft_core::snapshot::SnapshotMeta;
use heft_core::{HostId, Resource};
use heft_scanner::SnapshotStore;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;

pub(crate) const DAY: i64 = 24 * 3_600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SavedKind {
    DiskScan,
    Activity,
    ActivityHistory,
    FreeSpace,
}

impl SavedKind {
    pub const ALL: [Self; 4] = [
        Self::DiskScan,
        Self::Activity,
        Self::ActivityHistory,
        Self::FreeSpace,
    ];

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
    pub fn choices(kind: SavedKind) -> &'static [Self] {
        const CHOICES: [Keep; 5] = [
            Keep::Everything,
            Keep::FewerWithAge,
            Keep::Year,
            Keep::ThreeMonths,
            Keep::Month,
        ];
        match kind {
            SavedKind::DiskScan | SavedKind::Activity => &CHOICES,
            SavedKind::ActivityHistory | SavedKind::FreeSpace => &CHOICES[2..],
        }
    }

    pub fn longest_age_ms(self) -> Option<i64> {
        match self {
            Self::Everything | Self::FewerWithAge => None,
            Self::Month => Some(30 * DAY),
            Self::ThreeMonths => Some(90 * DAY),
            Self::Year => Some(366 * DAY),
        }
    }

    pub fn surplus<'a>(
        self,
        saved: impl IntoIterator<Item = &'a Saved>,
        now_ms: i64,
    ) -> Vec<&'a Saved> {
        let mut oldest_first: Vec<_> = saved.into_iter().collect();
        oldest_first.sort_by_key(|item| item.meta.created_at_ms);
        let mut places = HashSet::new();
        let latest: HashSet<&str> = oldest_first
            .iter()
            .rev()
            .filter(|item| places.insert(item.place()))
            .map(|item| item.meta.id.as_str())
            .collect();

        let mut periods = HashSet::new();
        oldest_first.retain(|item| {
            let is_first_of_period = period(item.meta.created_at_ms, now_ms)
                .is_none_or(|period| periods.insert((item.place(), period)));
            let age = now_ms - item.meta.created_at_ms;
            let is_too_old = self.longest_age_ms().is_some_and(|longest| age > longest);
            let is_crowded = self == Self::FewerWithAge && !is_first_of_period;
            let stays = item.meta.pinned || latest.contains(item.meta.id.as_str());
            (is_too_old || is_crowded) && !stays
        });
        oldest_first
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageRules {
    pub disk_scans: Keep,
    pub activity: Keep,
    pub activity_history: Keep,
    pub free_space: Keep,
}

impl Default for StorageRules {
    fn default() -> Self {
        Self {
            disk_scans: Keep::Everything,
            activity: Keep::Everything,
            activity_history: Keep::Year,
            free_space: Keep::Year,
        }
    }
}

impl StorageRules {
    pub fn of(&self, kind: SavedKind) -> Keep {
        match kind {
            SavedKind::DiskScan => self.disk_scans,
            SavedKind::Activity => self.activity,
            SavedKind::ActivityHistory => self.activity_history,
            SavedKind::FreeSpace => self.free_space,
        }
    }

    pub fn with(mut self, kind: SavedKind, keep: Keep) -> Self {
        match kind {
            SavedKind::DiskScan => self.disk_scans = keep,
            SavedKind::Activity => self.activity = keep,
            SavedKind::ActivityHistory => self.activity_history = keep,
            SavedKind::FreeSpace => self.free_space = keep,
        }
        self
    }
}

#[derive(Debug, Clone)]
pub struct Saved {
    pub meta: SnapshotMeta,
    pub bytes: u64,
}

pub(crate) type Place<'a> = (&'a HostId, &'a str);

impl Saved {
    pub(crate) fn place(&self) -> Place<'_> {
        (&self.meta.host_id, &self.meta.root_path)
    }

    pub fn kind(&self) -> SavedKind {
        SavedKind::of(&self.meta)
    }
}

#[derive(Debug, Clone, Default)]
pub struct StorageUse {
    pub saved: Vec<Saved>,
    pub saved_folder: PathBuf,
    pub free_space: FreeSpaceUse,
    pub activity_history: ActivityUse,
    pub(crate) activity_moments: Option<(String, usize)>,
}

impl StorageUse {
    pub(crate) fn measure(
        saved_folder: PathBuf,
        free_space: FreeSpaceUse,
        activity_history: ActivityUse,
    ) -> anyhow::Result<Self> {
        let store = SnapshotStore::at(&saved_folder)?;
        let saved = read_saved(&store)?;
        let latest_activity = saved.iter().find(|item| item.kind() == SavedKind::Activity);
        let activity_moments = latest_activity.and_then(|item| {
            let opened = store.load(&item.meta.id).ok()?;
            Some((item.meta.id.clone(), 1 + opened.telemetry_history.len()))
        });
        Ok(Self {
            saved,
            saved_folder,
            free_space,
            activity_history,
            activity_moments,
        })
    }

    pub fn of(&self, kind: SavedKind) -> impl Iterator<Item = &Saved> {
        self.saved.iter().filter(move |item| item.kind() == kind)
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

pub(crate) fn tidy(
    store: &SnapshotStore,
    rules: &StorageRules,
    now_ms: i64,
) -> anyhow::Result<Vec<String>> {
    let saved = read_saved(store)?;
    let mut removed = Vec::new();
    for kind in [SavedKind::DiskScan, SavedKind::Activity] {
        let of_kind = saved.iter().filter(|item| item.kind() == kind);
        for item in rules.of(kind).surplus(of_kind, now_ms) {
            store.delete(&item.meta.id)?;
            removed.push(item.meta.id.clone());
        }
    }
    Ok(removed)
}

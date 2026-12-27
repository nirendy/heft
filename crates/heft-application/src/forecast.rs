use crate::activity::ActivityHost;
use crate::free_space::RecordedHost;
use crate::storage::{DAY, Place, Saved, SavedKind, StorageRules, StorageUse};
use heft_core::HostId;
use std::collections::BTreeMap;

const STEP: i64 = 14 * DAY;
const STEPS: i64 = 26;
const RECENT: i64 = 30 * DAY;
const SHORTEST_SAMPLE: i64 = 7 * DAY;
const SHORTEST_INTERVAL: i64 = DAY / 24;
const ACTIVITY_MOMENTS: usize = 61;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScanPace {
    #[default]
    AsNow,
    Weekly,
    Daily,
}

impl ScanPace {
    pub const ALL: [Self; 3] = [Self::AsNow, Self::Weekly, Self::Daily];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoragePlan {
    pub rules: StorageRules,
    pub pace: ScanPace,
    pub most_scan_items: usize,
    pub includes_activity_history: bool,
}

pub type Amounts = [u64; SavedKind::ALL.len()];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForecastPoint {
    pub at_ms: i64,
    pub hosts: BTreeMap<HostId, Amounts>,
}

impl ForecastPoint {
    pub fn amount(&self, kind: SavedKind) -> u64 {
        self.hosts.values().map(|host| host[kind as usize]).sum()
    }

    pub fn total(&self) -> u64 {
        SavedKind::ALL.iter().map(|kind| self.amount(*kind)).sum()
    }
}

impl StorageUse {
    pub fn now(&self, now_ms: i64) -> ForecastPoint {
        let free_space = |host: &RecordedHost| host.minutes as f64;
        self.point(
            now_ms,
            self.saved.iter(),
            free_space,
            ActivityHost::parts_now,
        )
    }

    pub fn forecast(&self, plan: &StoragePlan, now_ms: i64) -> Vec<ForecastPoint> {
        let coming = self.coming(plan, now_ms);
        let all: Vec<_> = self.saved.iter().chain(&coming).collect();
        let later = (1..=STEPS).map(|step| {
            let at_ms = now_ms + step * STEP;
            let saved = || {
                let so_far = all.iter().copied();
                so_far.filter(|item| item.meta.created_at_ms <= at_ms)
            };
            let surplus = |kind| {
                let of_kind = saved().filter(move |item| item.kind() == kind);
                plan.rules.of(kind).surplus(of_kind, at_ms)
            };
            let free_space_age = plan.rules.free_space.longest_age_ms();
            let activity_age = plan.rules.activity_history.longest_age_ms();
            let mut point = self.point(
                at_ms,
                saved(),
                |host| host.minutes_at(at_ms, now_ms, free_space_age),
                |host| host.parts_at(at_ms, now_ms, activity_age),
            );
            for kind in [SavedKind::DiskScan, SavedKind::Activity] {
                for item in surplus(kind) {
                    if let Some(host) = point.hosts.get_mut(&item.meta.host_id) {
                        host[kind as usize] -= item.bytes;
                    }
                }
            }
            point
        });
        std::iter::once(self.now(now_ms)).chain(later).collect()
    }

    fn point<'a>(
        &self,
        at_ms: i64,
        saved: impl Iterator<Item = &'a Saved>,
        minutes: impl Fn(&RecordedHost) -> f64,
        activity_parts: impl Fn(&ActivityHost) -> f64,
    ) -> ForecastPoint {
        let mut hosts: BTreeMap<HostId, Amounts> = BTreeMap::new();
        for item in saved {
            hosts.entry(item.meta.host_id.clone()).or_default()[item.kind() as usize] += item.bytes;
        }
        for host in &self.free_space.hosts {
            let bytes = minutes(host) * self.free_space.bytes_of_minute();
            hosts.entry(host.host_id.clone()).or_default()[SavedKind::FreeSpace as usize] =
                bytes as u64;
        }
        for host in &self.activity_history.hosts {
            let bytes = activity_parts(host) * self.activity_history.bytes_of_part();
            let amounts = hosts.entry(host.host_id().clone()).or_default();
            amounts[SavedKind::ActivityHistory as usize] = bytes as u64;
        }
        ForecastPoint { at_ms, hosts }
    }

    fn coming(&self, plan: &StoragePlan, now_ms: i64) -> Vec<Saved> {
        let mut places: BTreeMap<(usize, Place<'_>), Vec<&Saved>> = BTreeMap::new();
        for item in &self.saved {
            let place = (item.kind() as usize, item.place());
            places.entry(place).or_default().push(item);
        }
        let mut coming = Vec::new();
        for items in places.values() {
            let Some(latest) = items.iter().max_by_key(|item| item.meta.created_at_ms) else {
                continue;
            };
            let every = match (latest.kind(), plan.pace) {
                (SavedKind::DiskScan, ScanPace::Weekly) => self.is_latest_scan(latest).then_some(7),
                (SavedKind::DiskScan, ScanPace::Daily) => self.is_latest_scan(latest).then_some(1),
                _ => None,
            };
            let as_now = || match (latest.kind(), plan.pace) {
                (SavedKind::DiskScan, ScanPace::Weekly | ScanPace::Daily) => None,
                _ => interval(items, now_ms),
            };
            let Some(interval) = every.map(|days| days * DAY).or_else(as_now) else {
                continue;
            };
            let bytes = self.next_size(latest, plan);
            for number in 1..=STEPS * STEP / interval {
                let mut meta = latest.meta.clone();
                meta.id = format!("{}+{number}", meta.id);
                meta.created_at_ms = now_ms + number * interval;
                meta.pinned = false;
                coming.push(Saved { meta, bytes });
            }
        }
        coming
    }

    fn is_latest_scan(&self, scan: &Saved) -> bool {
        self.of(SavedKind::DiskScan).all(|other| {
            other.meta.host_id != scan.meta.host_id
                || other.meta.created_at_ms <= scan.meta.created_at_ms
        })
    }

    fn next_size(&self, latest: &Saved, plan: &StoragePlan) -> u64 {
        let meta = &latest.meta;
        let share = match latest.kind() {
            SavedKind::DiskScan => {
                let items = meta.total_files.max(meta.node_count as u64);
                let kept = items.min(plan.most_scan_items as u64);
                kept as f64 / meta.node_count.max(1) as f64
            }
            _ => match &self.activity_moments {
                Some((id, moments)) if *id == meta.id => {
                    let recent = if *moments > 1 {
                        *moments
                    } else {
                        ACTIVITY_MOMENTS
                    };
                    let next = if plan.includes_activity_history {
                        recent
                    } else {
                        1
                    };
                    next as f64 / *moments as f64
                }
                _ => 1.0,
            },
        };
        (latest.bytes as f64 * share) as u64
    }
}

fn interval(items: &[&Saved], now_ms: i64) -> Option<i64> {
    let ages = items.iter().map(|item| now_ms - item.meta.created_at_ms);
    let recent = ages.clone().filter(|age| *age <= RECENT).count() as i64;
    let sample = ages.max()?.clamp(SHORTEST_SAMPLE, RECENT);
    (recent > 0).then(|| (sample / recent).max(SHORTEST_INTERVAL))
}

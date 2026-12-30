use heft_application::{FreeSpace, ScanState};
use heft_core::snapshot::{HostSnapshot, SnapshotMeta};
use heft_core::tree::DiskTree;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
const NARROWEST_ZOOM_MS: i64 = HOUR_MS;
const READ_FREE_SPACE_EVERY: Duration = Duration::from_secs(60);
const WORTH_A_SCAN: u64 = 10 << 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moment {
    Now,
    Saved(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ShownTime {
    #[default]
    Now,
    Scan(String),
    Change {
        before: String,
        after: Moment,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub from: i64,
    pub to: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TimeRange {
    #[default]
    TwoWeeks,
    Month,
    Year,
}

#[derive(Default)]
pub struct TimeBar {
    pub range: TimeRange,
    pub zoom: Option<Span>,
    pub drag_from: Option<i64>,
    pub unexplained: Option<Span>,
    pub menu_scan: Option<String>,
    pub new_label: String,
    pub scanned_at: Option<i64>,
    pub free: Vec<FreeSpace>,
    shown: ShownTime,
    favorite_scan: Option<String>,
    pub load_favorites: bool,
    trees: HashMap<String, Option<Arc<DiskTree>>>,
    has_to_find_folder: bool,
    free_asked: Option<(TimeRange, Option<Span>, Instant)>,
    ignored_at_free: Option<u64>,
    pub has_plot: bool,
}

pub struct ShownTrees<'a> {
    pub sizes: Option<&'a Arc<DiskTree>>,
    pub before: Option<&'a Arc<DiskTree>>,
}

impl Span {
    pub fn between(one: i64, other: i64) -> Self {
        Self {
            from: one.min(other),
            to: one.max(other),
        }
    }

    pub fn around(scans: &[&SnapshotMeta]) -> Option<Self> {
        let times = || scans.iter().map(|scan| scan.created_at_ms);
        let (from, to) = (times().min()?, times().max()?);
        let margin = ((to - from) / 2).max(NARROWEST_ZOOM_MS / 2);
        Some(Self {
            from: from - margin,
            to: to + margin,
        })
    }

    pub fn contains(self, at_ms: i64) -> bool {
        (self.from..=self.to).contains(&at_ms)
    }

    pub fn length(self) -> i64 {
        (self.to - self.from).max(1)
    }
}

impl TimeRange {
    pub const ALL: [Self; 3] = [Self::TwoWeeks, Self::Month, Self::Year];

    pub fn until(self, now_ms: i64) -> Span {
        let days = match self {
            Self::TwoWeeks => 14,
            Self::Month => 31,
            Self::Year => 365,
        };
        Span {
            from: now_ms - days * DAY_MS,
            to: now_ms,
        }
    }
}

impl ShownTime {
    pub fn change(one: &SnapshotMeta, other: Option<&SnapshotMeta>) -> Self {
        let Some(other) = other else {
            return Self::Change {
                before: one.id.clone(),
                after: Moment::Now,
            };
        };
        let (before, after) = if one.created_at_ms <= other.created_at_ms {
            (one, other)
        } else {
            (other, one)
        };
        Self::Change {
            before: before.id.clone(),
            after: Moment::Saved(after.id.clone()),
        }
    }

    pub fn shown_scan(&self) -> Option<&str> {
        match self {
            Self::Scan(id)
            | Self::Change {
                after: Moment::Saved(id),
                ..
            } => Some(id),
            _ => None,
        }
    }

    pub fn earlier_scan(&self) -> Option<&str> {
        match self {
            Self::Change { before, .. } => Some(before),
            _ => None,
        }
    }

    pub fn uses(&self, id: &str) -> bool {
        self.shown_scan() == Some(id) || self.earlier_scan() == Some(id)
    }

    fn scans(&self) -> impl Iterator<Item = &str> {
        self.shown_scan().into_iter().chain(self.earlier_scan())
    }
}

impl TimeBar {
    pub fn shown(&self) -> &ShownTime {
        &self.shown
    }

    pub fn show(&mut self, shown: ShownTime) {
        self.unexplained = None;
        self.has_to_find_folder = shown != ShownTime::Now;
        self.favorite_scan = None;
        self.trees.retain(|id, _| shown.uses(id));
        self.shown = shown;
    }

    pub fn favorite_baseline(&self) -> Option<&DiskTree> {
        self.trees.get(self.favorite_scan.as_ref()?)?.as_deref()
    }

    pub fn compare_favorites(
        &mut self,
        scans: &[&SnapshotMeta],
        inspected: Option<&SnapshotMeta>,
        running: bool,
    ) {
        let latest = self.previous_scan(scans, inspected, running);
        if self.favorite_scan.as_deref() != latest {
            self.favorite_scan = latest.map(str::to_owned);
            self.trees
                .retain(|id, _| self.shown.uses(id) || Some(id.as_str()) == latest);
        }
    }

    fn previous_scan<'a>(
        &self,
        scans: &[&'a SnapshotMeta],
        inspected: Option<&SnapshotMeta>,
        running: bool,
    ) -> Option<&'a str> {
        if running {
            return None;
        }
        let at = match self.shown.shown_scan() {
            Some(id) => scans.iter().find(|scan| scan.id == id)?.created_at_ms,
            None => inspected
                .map(|scan| scan.created_at_ms)
                .or(self.scanned_at)?,
        };
        let earlier = scans.partition_point(|scan| scan.created_at_ms < at);
        scans[..earlier].last().map(|scan| scan.id.as_str())
    }

    pub fn scans_to_load(&mut self) -> Vec<String> {
        let load_favorites = std::mem::take(&mut self.load_favorites);
        let missing = self
            .shown
            .scans()
            .chain(
                self.favorite_scan
                    .as_deref()
                    .filter(|id| load_favorites && !self.shown.uses(id)),
            )
            .filter(|id| !self.trees.contains_key(*id));
        let missing: Vec<String> = missing.map(str::to_owned).collect();
        self.trees
            .extend(missing.iter().map(|id| (id.clone(), None)));
        missing
    }

    pub fn receive(&mut self, snapshot: &HostSnapshot) {
        if let Some(tree) = self.trees.get_mut(&snapshot.meta.id) {
            *tree = snapshot.disk.clone().map(Arc::new);
        }
    }

    pub fn trees<'a>(&'a self, scan: &'a ScanState) -> Option<ShownTrees<'a>> {
        let saved = |id: &str| self.trees.get(id)?.as_ref();
        let sizes = match self.shown.shown_scan() {
            Some(id) => Some(saved(id)?),
            None if self.shown == ShownTime::Now => scan.tree(),
            None => scan.settled_tree(),
        };
        let before = match self.shown.earlier_scan() {
            Some(id) => Some(saved(id)?),
            None => None,
        };
        Some(ShownTrees { sizes, before })
    }

    pub fn folder_in_every_scan(&mut self, scan: &ScanState, folder: &str) -> Option<String> {
        if !self.has_to_find_folder {
            return None;
        }
        let trees = self.trees(scan)?;
        let trees = || trees.sizes.into_iter().chain(trees.before);
        let is_everywhere = |folder: &str| trees().all(|t| t.find_by_path(folder).is_some());
        let roots = trees().map(|tree| tree.root_path.as_str());
        let shared = roots.max_by_key(|root| root.len());
        let found = shared
            .filter(|_| !is_everywhere(folder))
            .filter(|root| is_everywhere(root))
            .map(str::to_owned);
        self.has_to_find_folder = false;
        found
    }

    pub fn visible(&self, now_ms: i64) -> Span {
        self.zoom.unwrap_or_else(|| self.range.until(now_ms))
    }

    pub fn free_space_to_read(&mut self, now_ms: i64) -> Option<Span> {
        let is_current = self.free_asked.is_some_and(|(range, zoom, asked)| {
            (range, zoom) == (self.range, self.zoom) && asked.elapsed() < READ_FREE_SPACE_EVERY
        });
        if is_current {
            return None;
        }
        self.free_asked = Some((self.range, self.zoom, Instant::now()));
        Some(self.visible(now_ms))
    }

    pub fn free_at(&self, at_ms: i64) -> Option<u64> {
        const NEAR_MS: i64 = 2 * HOUR_MS;
        let after = self.free.partition_point(|point| point.at_ms < at_ms);
        let around = self.free[after.saturating_sub(1)..].iter().take(2);
        let nearest = around.min_by_key(|point| (point.at_ms - at_ms).abs())?;
        ((nearest.at_ms - at_ms).abs() <= NEAR_MS).then_some(nearest.bytes)
    }

    pub fn moved_enough_to_scan(&self, scanned_at: i64, free_now: u64) -> Option<i64> {
        let at_scan = self.free_at(scanned_at)?;
        let is_worth_it = |known: u64| known.abs_diff(free_now) >= WORTH_A_SCAN;
        let is_new = self.ignored_at_free.is_none_or(is_worth_it);
        let moved = free_now.cast_signed() - at_scan.cast_signed();
        (is_worth_it(at_scan) && is_new).then_some(moved)
    }

    pub fn ignore_move(&mut self, free_now: Option<u64>) {
        self.ignored_at_free = free_now;
    }
}

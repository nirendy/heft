use heft_application::{BrowseReply, BrowseRequest, BrowseRow, MarkGroup, Place, RowSource};
use heft_core::HostId;
use heft_core::listing::{EntryKind, ListError};
use heft_core::tree::{DiskTree, VirtualNodeId, VirtualNodeKind, VirtualTree};
use heft_lenses::{LensEngine, LensRoute};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering as Memory};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const REFRESH_EVERY: Duration = Duration::from_secs(2);
const REST_PER_ANSWER: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BrowseColumn {
    Name,
    Size,
    Date(crate::dates::DateColumn),
    Lens(usize),
}

pub struct BrowseSource<'a> {
    pub sizes: Option<&'a Arc<DiskTree>>,
    pub is_saved: bool,
    pub lenses: &'a Arc<LensEngine>,
    pub knows_home: bool,
}

struct Asked {
    place: Place,
    is_saved: bool,
    sizes: Weak<DiskTree>,
    lenses: Weak<LensEngine>,
    at: Instant,
    took: Option<Duration>,
}

#[derive(Clone)]
struct Stop {
    place: Place,
    opened: Vec<OpenedGroup>,
}

#[derive(Clone)]
struct OpenedGroup {
    dimension: String,
    folder: String,
}

pub struct BrowseState {
    pub folder: String,
    pub gather: bool,
    pub matched_bytes: Option<u64>,
    pub show_hidden: bool,
    pub query: String,
    pub sort: (BrowseColumn, bool),
    pub selected: BTreeSet<String>,
    pub cursor: Option<String>,
    pub address: Option<String>,
    pub scroll_to_cursor: bool,
    pub hovered: Option<u64>,
    lens_columns: Vec<String>,
    anchor: Option<String>,
    opened: Vec<OpenedGroup>,
    back: Vec<Stop>,
    forward: Vec<Stop>,
    rows: Vec<BrowseRow>,
    shown: Vec<usize>,
    source: RowSource,
    chart: Arc<VirtualTree>,
    chart_version: u64,
    error: Option<ListError>,
    asked: Option<Asked>,
    ticket: u64,
    is_answered: bool,
}

pub fn parent_of(path: &str) -> Option<&str> {
    let (parent, name) = path.rsplit_once('/')?;
    (!name.is_empty()).then_some(if parent.is_empty() { "/" } else { parent })
}

fn step_towards(folder: &str, inside: &str) -> Option<String> {
    let rest = inside
        .strip_prefix(folder.trim_end_matches('/'))?
        .strip_prefix('/')?;
    let name = rest.split('/').next().filter(|name| !name.is_empty())?;
    Some(format!("{}/{name}", folder.trim_end_matches('/')))
}

fn is_folder(row: &BrowseRow) -> bool {
    row.item()
        .is_some_and(|item| item.entry.kind == EntryKind::Folder)
}

fn nothing_drawn() -> Arc<VirtualTree> {
    Arc::new(VirtualTree {
        root: 0,
        nodes: Vec::new(),
        unit_label: String::new(),
        unit: Default::default(),
    })
}

fn new_ticket() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Memory::Relaxed) + 1
}

fn new_chart_version() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Memory::Relaxed) + 1
}

impl BrowseState {
    pub fn new(folder: String) -> Self {
        Self {
            folder,
            gather: false,
            matched_bytes: None,
            show_hidden: true,
            query: String::new(),
            sort: (BrowseColumn::Size, true),
            selected: BTreeSet::new(),
            cursor: None,
            address: None,
            scroll_to_cursor: false,
            hovered: None,
            lens_columns: Vec::new(),
            anchor: None,
            opened: Vec::new(),
            back: Vec::new(),
            forward: Vec::new(),
            rows: Vec::new(),
            shown: Vec::new(),
            source: RowSource::Live,
            chart: nothing_drawn(),
            chart_version: 0,
            error: None,
            asked: None,
            ticket: 0,
            is_answered: false,
        }
    }

    pub fn error(&self) -> Option<&ListError> {
        self.error.as_ref()
    }

    pub fn source(&self) -> RowSource {
        self.source
    }

    pub fn chart(&self) -> (&Arc<VirtualTree>, u64) {
        (&self.chart, self.chart_version)
    }

    pub fn waiting_for(&self) -> Option<Duration> {
        let asked = self.asked.as_ref().filter(|asked| asked.took.is_none())?;
        Some(asked.at.elapsed())
    }

    pub fn is_answered(&self) -> bool {
        self.is_answered
    }

    pub fn awaits(&self, ticket: u64) -> bool {
        self.ticket == ticket && self.waiting_for().is_some()
    }

    pub fn all_rows(&self) -> impl Iterator<Item = &BrowseRow> {
        self.rows.iter()
    }

    pub fn len(&self) -> usize {
        self.shown.len()
    }

    pub fn row(&self, index: usize) -> &BrowseRow {
        &self.rows[self.shown[index]]
    }

    pub fn shown(&self) -> impl Iterator<Item = &BrowseRow> {
        self.shown.iter().map(|&index| &self.rows[index])
    }

    pub fn selection(&self) -> impl Iterator<Item = &BrowseRow> {
        self.shown().filter(|row| self.selected.contains(row.key()))
    }

    pub fn position(&self, key: &str) -> Option<usize> {
        self.shown().position(|row| row.key() == key)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    fn stop(&self, route: &LensRoute) -> Stop {
        Stop {
            place: Place {
                folder: self.folder.clone(),
                route: route.clone(),
                gather: self.gather,
            },
            opened: self.opened.clone(),
        }
    }

    fn leave(&mut self, route: &LensRoute) {
        let stop = self.stop(route);
        self.back.push(stop);
        self.forward.clear();
    }

    pub fn open_folder(&mut self, route: &LensRoute, folder: &str) {
        if folder != self.folder {
            self.leave(route);
            self.gather = false;
            self.enter(folder.to_owned());
        }
    }

    pub fn open_group(&mut self, route: &mut LensRoute, group: &MarkGroup) {
        self.open_marks(route, [(group.dimension.as_str(), group.mark.as_deref())]);
    }

    fn open_marks<'a>(
        &mut self,
        route: &mut LensRoute,
        marks: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
    ) {
        self.leave(route);
        for (dimension, mark) in marks {
            route.narrow(dimension, mark);
            self.opened.push(OpenedGroup {
                dimension: dimension.to_owned(),
                folder: self.folder.clone(),
            });
        }
        self.enter(self.folder.clone());
    }

    pub fn open_in_chart(&mut self, route: &mut LensRoute, id: VirtualNodeId) {
        let chart = self.chart.clone();
        let nodes = chart.path_to_root(id).into_iter();
        let nodes: Vec<_> = nodes.filter_map(|id| chart.get(id)).collect();
        let marks: Vec<_> = nodes
            .iter()
            .filter_map(|node| match &node.kind {
                VirtualNodeKind::DimensionBucket { dimension, mark } => {
                    Some((dimension.as_str(), mark.as_deref()))
                }
                _ => None,
            })
            .collect();
        let Some(node) = nodes.last() else {
            return;
        };
        let folder = match &node.kind {
            VirtualNodeKind::Directory { path } => Some(path.clone()),
            VirtualNodeKind::File { path } if marks.is_empty() => {
                if self.position(path).is_some() {
                    self.select_only(path);
                } else if let Some(parent) = parent_of(path) {
                    self.open_folder(route, parent);
                    self.select_only(path);
                }
                return;
            }
            VirtualNodeKind::File { path } => parent_of(path).map(str::to_owned),
            _ => None,
        };
        if !marks.is_empty() {
            self.open_marks(route, marks);
            if let Some(folder) = folder {
                self.enter(folder);
            }
        } else if let Some(folder) = folder {
            self.open_folder(route, &folder);
        }
    }

    pub fn show(&mut self, route: &mut LensRoute, path: &str) {
        if let Some(parent) = parent_of(path) {
            self.leave(route);
            *route = LensRoute::default();
            self.gather = false;
            self.opened.clear();
            self.enter(parent.to_owned());
            self.select_only(path);
        }
    }

    pub fn opened_here(&self, route: &LensRoute) -> Option<&str> {
        let is_open = |group: &&OpenedGroup| route.filters.contains_key(&group.dimension);
        let last = self.opened.iter().rev().find(is_open)?;
        (last.folder == self.folder).then_some(last.dimension.as_str())
    }

    pub fn go_up(&mut self, route: &mut LensRoute) {
        if let Some(dimension) = self.opened_here(route).map(str::to_owned) {
            self.leave(route);
            route.filters.remove(&dimension);
            self.opened.retain(|group| group.dimension != dimension);
            self.enter(self.folder.clone());
        } else if let Some(parent) = parent_of(&self.folder).map(str::to_owned) {
            self.open_folder(route, &parent);
        }
    }

    pub fn go_back(&mut self, route: &mut LensRoute) {
        if let Some(stop) = self.back.pop() {
            self.forward.push(self.stop(route));
            self.return_to(route, stop);
        }
    }

    pub fn go_forward(&mut self, route: &mut LensRoute) {
        if let Some(stop) = self.forward.pop() {
            self.back.push(self.stop(route));
            self.return_to(route, stop);
        }
    }

    fn return_to(&mut self, route: &mut LensRoute, stop: Stop) {
        *route = stop.place.route;
        self.gather = stop.place.gather;
        self.opened = stop.opened;
        self.enter(stop.place.folder);
    }

    fn enter(&mut self, folder: String) {
        let came_from = std::mem::replace(&mut self.folder, folder);
        self.rows.clear();
        self.is_answered = false;
        self.matched_bytes = None;
        self.shown.clear();
        self.error = None;
        self.query.clear();
        self.address = None;
        self.clear_selection();
        self.hovered = None;
        if let Some(child) = step_towards(&self.folder, &came_from) {
            self.select_only(&child);
        }
    }

    pub fn show_columns(&mut self, lens_columns: Vec<String>) {
        if self.lens_columns != lens_columns {
            let sorted = match self.sort.0 {
                BrowseColumn::Lens(index) => self.lens_columns.get(index),
                _ => None,
            };
            if let Some(name) = sorted {
                let moved = lens_columns.iter().position(|column| column == name);
                self.sort.0 = moved.map_or(BrowseColumn::Size, BrowseColumn::Lens);
            }
            self.lens_columns = lens_columns;
            self.arrange();
        }
    }

    pub fn lens_columns(&self) -> &[String] {
        &self.lens_columns
    }

    pub fn sort_by(&mut self, column: BrowseColumn) {
        self.sort = if self.sort.0 == column {
            (column, !self.sort.1)
        } else {
            let largest_first = matches!(column, BrowseColumn::Size | BrowseColumn::Date(_));
            (column, largest_first)
        };
        self.arrange();
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.cursor = None;
        self.anchor = None;
        self.scroll_to_cursor = false;
    }

    pub(crate) fn retain_selection(&mut self, keep: impl Fn(&str) -> bool) {
        self.selected.retain(|key| keep(key));
        if self.cursor.as_deref().is_some_and(|key| !keep(key)) {
            self.cursor = None;
            self.scroll_to_cursor = false;
        }
        if self.anchor.as_deref().is_some_and(|key| !keep(key)) {
            self.anchor = None;
        }
    }

    pub fn folder_access(&self) -> Option<bool> {
        let asked = self.asked.as_ref()?;
        if asked.place.gather
            || self.gather
            || asked.place.folder != self.folder
            || asked.took.is_none()
        {
            return None;
        }
        match self.error() {
            Some(ListError::Denied) => Some(false),
            None if self.source == RowSource::Live => Some(true),
            _ => None,
        }
    }

    pub fn select_only(&mut self, key: &str) {
        self.selected = BTreeSet::from([key.to_owned()]);
        self.cursor = Some(key.to_owned());
        self.anchor = self.cursor.clone();
        self.scroll_to_cursor = true;
    }

    pub fn toggle_selected(&mut self, key: &str) {
        if !self.selected.remove(key) {
            self.selected.insert(key.to_owned());
        }
        self.cursor = Some(key.to_owned());
        self.anchor = self.cursor.clone();
    }

    pub fn extend_to(&mut self, index: usize) {
        let from = self
            .anchor
            .as_deref()
            .and_then(|key| self.position(key))
            .unwrap_or(index);
        let range = from.min(index)..=from.max(index);
        self.selected = range.map(|i| self.row(i).key().to_owned()).collect();
        self.cursor = Some(self.row(index).key().to_owned());
        self.scroll_to_cursor = true;
    }

    pub fn select_all(&mut self) {
        self.selected = self.shown().map(|row| row.key().to_owned()).collect();
    }

    pub fn next_request(
        &mut self,
        host_id: &HostId,
        route: &LensRoute,
        evidence: &BrowseSource<'_>,
    ) -> Option<BrowseRequest> {
        let sizes = evidence.sizes.map(Arc::downgrade).unwrap_or_default();
        let lenses = Arc::downgrade(evidence.lenses);
        let settled = self.asked.as_ref().is_some_and(|asked| {
            asked.place.folder == self.folder
                && asked.place.route == *route
                && asked.place.gather == self.gather
                && asked.is_saved == evidence.is_saved
                && asked.sizes.ptr_eq(&sizes)
                && asked.lenses.ptr_eq(&lenses)
                && self.next_refresh().is_none_or(|wait| !wait.is_zero())
        });
        if settled {
            return None;
        }
        self.ticket = new_ticket();
        let place = self.stop(route).place;
        self.asked = Some(Asked {
            place: place.clone(),
            is_saved: evidence.is_saved,
            sizes,
            lenses,
            at: Instant::now(),
            took: None,
        });
        Some(BrowseRequest {
            host_id: host_id.clone(),
            ticket: self.ticket,
            place,
            sizes: evidence.sizes.cloned(),
            is_saved: evidence.is_saved,
            lenses: evidence.lenses.clone(),
            knows_home: evidence.knows_home,
        })
    }

    pub fn refresh_soon(&mut self) {
        self.asked = None;
    }

    pub fn next_refresh(&self) -> Option<Duration> {
        let asked = self.asked.as_ref()?;
        let took = asked.took?;
        let every = REFRESH_EVERY.max(took * REST_PER_ANSWER);
        (!asked.is_saved).then(|| (every + took).saturating_sub(asked.at.elapsed()))
    }

    pub fn receive(&mut self, ticket: u64, reply: Result<BrowseReply, ListError>) {
        let Some(asked) = self.asked.as_mut().filter(|_| ticket == self.ticket) else {
            return;
        };
        asked.took = Some(asked.at.elapsed());
        self.is_answered = true;
        let chart = match reply {
            Ok(reply) => {
                asked.place.folder.clone_from(&reply.folder);
                self.folder = reply.folder;
                self.source = reply.source;
                self.matched_bytes = reply.matched_bytes;
                self.rows = reply.rows;
                self.error = None;
                reply.chart
            }
            Err(error) => {
                self.error = Some(error);
                self.matched_bytes = None;
                self.rows.clear();
                VirtualTree::clone(&nothing_drawn())
            }
        };
        if *self.chart != chart {
            self.chart = Arc::new(chart);
            self.chart_version = new_chart_version();
        }
        self.arrange();
        let present: BTreeSet<&str> = self.rows.iter().map(BrowseRow::key).collect();
        self.selected.retain(|key| present.contains(key.as_str()));
    }

    pub fn arrange(&mut self) {
        let query = self.query.trim().to_lowercase();
        let (column, descending) = self.sort;
        let rows = &self.rows;
        let is_hidden = |row: &BrowseRow| row.item().is_some_and(|item| item.entry.is_hidden());
        self.shown = (0..rows.len())
            .filter(|&i| self.show_hidden || !is_hidden(&rows[i]))
            .filter(|&i| query.is_empty() || rows[i].name().to_lowercase().contains(&query))
            .collect();
        let dimension = match column {
            BrowseColumn::Lens(index) => self.lens_columns.get(index).map(String::as_str),
            _ => None,
        };
        let is_measured = |row: &BrowseRow| is_folder(row) && row.bytes().is_some();
        let unknown = if rows.iter().any(is_measured) {
            0
        } else {
            u64::MAX
        };
        let size_rank = |row: &BrowseRow| {
            let unknown = if is_folder(row) { unknown } else { 0 };
            row.bytes().unwrap_or(unknown)
        };
        let names: Vec<String> = rows.iter().map(|row| row.name().to_lowercase()).collect();
        self.shown.sort_by(|&a, &b| {
            let (left, right) = (&rows[a], &rows[b]);
            let mark = |i: usize| dimension.and_then(|name| rows[i].mark(name));
            let order = match column {
                BrowseColumn::Name => names[a].cmp(&names[b]),
                BrowseColumn::Size => size_rank(left).cmp(&size_rank(right)),
                BrowseColumn::Date(date) => match (date.seconds(left), date.seconds(right)) {
                    (Some(a), Some(b)) => a.cmp(&b),
                    (None, None) => Ordering::Equal,
                    (None, Some(_)) => return Ordering::Greater,
                    (Some(_), None) => return Ordering::Less,
                },
                BrowseColumn::Lens(_) => match (mark(a), mark(b)) {
                    (Some(left), Some(right)) => left.cmp(right),
                    (None, None) => Ordering::Equal,
                    (left, _) if left.is_none() != descending => Ordering::Greater,
                    _ => Ordering::Less,
                },
            };
            let order = if descending { order.reverse() } else { order };
            order.then_with(|| names[a].cmp(&names[b]))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_application::BrowseItem;
    use heft_core::listing::Entry;
    use heft_core::tree::VirtualNode;
    use heft_lenses::starter_config;
    use std::collections::BTreeMap;

    fn row(name: &str, bytes: Option<u64>, care: Option<&str>) -> BrowseRow {
        let marks = care.map(|mark| ("Care".to_owned(), mark.to_owned()));
        BrowseRow::Item(BrowseItem {
            entry: Entry {
                path: format!("/work/{name}"),
                name: name.into(),
                kind: EntryKind::File,
                bytes: bytes.unwrap_or(0),
                modified: 0,
                created: None,
                accessed: None,
                identity: None,
            },
            bytes,
            marks: Arc::new(marks.into_iter().collect::<BTreeMap<_, _>>()),
        })
    }

    fn group(mark: &str) -> MarkGroup {
        MarkGroup {
            address: format!("lens://Care={mark}"),
            label: mark.into(),
            dimension: "Care".into(),
            mark: Some(mark.into()),
            bytes: 1,
            files: 1,
        }
    }

    fn engine() -> Arc<LensEngine> {
        Arc::new(LensEngine::new(starter_config("/work")).unwrap())
    }

    fn reply(folder: &str, rows: Vec<BrowseRow>) -> Result<BrowseReply, ListError> {
        Ok(BrowseReply {
            folder: folder.into(),
            source: RowSource::Live,
            matched_bytes: None,
            rows,
            chart: VirtualTree::clone(&nothing_drawn()),
        })
    }

    struct Session {
        browse: BrowseState,
        route: LensRoute,
        lenses: Arc<LensEngine>,
    }

    impl Session {
        fn ask(&mut self) -> Option<BrowseRequest> {
            let evidence = BrowseSource {
                sizes: None,
                is_saved: false,
                lenses: &self.lenses,
                knows_home: true,
            };
            self.browse
                .next_request(&HostId::LOCAL, &self.route, &evidence)
        }

        fn names(&self) -> Vec<&str> {
            self.browse.shown().map(BrowseRow::name).collect()
        }
    }

    fn at(folder: &str) -> Session {
        Session {
            browse: BrowseState::new(folder.into()),
            route: LensRoute::default(),
            lenses: engine(),
        }
    }

    fn loaded() -> Session {
        let mut session = at("/work");
        session
            .browse
            .show_columns(vec!["Care".into(), "Tool".into()]);
        let request = session.ask().unwrap();
        let rows = vec![
            row("b.txt", Some(20), Some("Review")),
            row(".cache", Some(90), None),
            row("a.txt", None, Some("Important")),
            row("c.txt", Some(50), Some("Review")),
        ];
        session.browse.receive(request.ticket, reply("/work", rows));
        session
    }

    #[test]
    fn rows_sort_by_size_name_and_mark() {
        let mut session = loaded();
        assert_eq!(session.names(), [".cache", "c.txt", "b.txt", "a.txt"]);
        session.browse.sort_by(BrowseColumn::Lens(0));
        assert_eq!(session.names(), ["a.txt", "b.txt", "c.txt", ".cache"]);
        session.browse.sort_by(BrowseColumn::Lens(0));
        assert_eq!(session.names(), ["b.txt", "c.txt", "a.txt", ".cache"]);
        session
            .browse
            .show_columns(vec!["Tool".into(), "Care".into()]);
        assert_eq!(session.browse.sort.0, BrowseColumn::Lens(1));
        session.browse.show_columns(vec!["Tool".into()]);
        assert_eq!(session.browse.sort.0, BrowseColumn::Size);
        session.browse.show_hidden = false;
        session.browse.sort_by(BrowseColumn::Name);
        assert_eq!(session.names(), ["a.txt", "b.txt", "c.txt"]);
        session.browse.query = "B.".into();
        session.browse.arrange();
        assert_eq!(session.names(), ["b.txt"]);
    }

    #[test]
    fn folders_without_a_size_lead_only_when_nothing_was_scanned() {
        let folder = |name: &str, bytes| {
            let mut row = row(name, bytes, None);
            if let BrowseRow::Item(item) = &mut row {
                item.entry.kind = EntryKind::Folder;
            }
            row
        };
        for (scanned, order) in [
            (None, ["big", "new", "file"]),
            (Some(900), ["big", "file", "new"]),
        ] {
            let mut session = at("/work");
            let request = session.ask().unwrap();
            let rows = vec![
                row("file", Some(5), None),
                folder("new", None),
                folder("big", scanned),
            ];
            session.browse.receive(request.ticket, reply("/work", rows));
            assert_eq!(session.names(), order);
        }
    }

    #[test]
    fn a_late_answer_for_a_folder_already_left_is_ignored() {
        let mut session = loaded();
        assert!(session.ask().is_none());
        session.browse.open_folder(&session.route, "/work/one");
        let first = session.ask().unwrap();
        session.browse.go_back(&mut session.route);
        assert_eq!(session.browse.cursor.as_deref(), Some("/work/one"));
        let second = session.ask().unwrap();
        let wrong = reply("/work/one", vec![row("wrong", None, None)]);
        session.browse.receive(first.ticket, wrong);
        assert!(session.browse.waiting_for().is_some() && session.browse.len() == 0);
        let right = reply("/work", vec![row("right", None, None)]);
        session.browse.receive(second.ticket, right);
        assert_eq!(session.names(), ["right"]);
        assert!(session.browse.selected.is_empty());
    }

    #[test]
    fn a_home_on_another_host_resolves_once() {
        let mut session = at("~");
        let request = session.ask().unwrap();
        assert_eq!(request.place.folder, "~");
        session
            .browse
            .receive(request.ticket, reply("/home/example", Vec::new()));
        assert_eq!(session.browse.folder, "/home/example");
        assert!(session.ask().is_none());
    }

    #[test]
    fn new_filters_and_new_rules_ask_again() {
        let mut session = loaded();
        session.route.toggle("Care", Some("Review"));
        let request = session.ask().unwrap();
        let filters = &request.place.route.filters;
        assert_eq!(filters["Care"].as_deref(), Some("Review"));
        assert!(session.ask().is_none());
        session.lenses = engine();
        assert!(session.ask().is_some());
        session.route.toggle("Care", Some("Review"));
        assert!(session.route.filters.is_empty());
    }

    #[test]
    fn navigation_moves_between_parent_and_child() {
        let Session {
            mut browse,
            mut route,
            ..
        } = at("/work/app/src");
        browse.go_up(&mut route);
        assert_eq!(browse.folder, "/work/app");
        assert_eq!(browse.cursor.as_deref(), Some("/work/app/src"));
        for _ in 0..3 {
            browse.go_up(&mut route);
        }
        assert_eq!(browse.folder, "/");
        assert_eq!(browse.cursor.as_deref(), Some("/work"));
        browse.show(&mut route, "/work/app/main.rs");
        assert_eq!(browse.folder, "/work/app");
        assert!(browse.selected.contains("/work/app/main.rs"));
        browse.go_back(&mut route);
        assert_eq!(browse.folder, "/");
    }

    #[test]
    fn groups_open_and_close_like_folders() {
        let Session {
            mut browse,
            mut route,
            ..
        } = at("/work");
        route.arrange = vec!["Care".into()];
        browse.open_group(&mut route, &group("Review"));
        assert_eq!(route.filters["Care"].as_deref(), Some("Review"));
        assert!(route.next_groups().next().is_none());
        browse.open_folder(&route, "/work/app");
        browse.go_up(&mut route);
        assert_eq!(browse.folder, "/work");
        assert_eq!(browse.opened_here(&route), Some("Care"));
        browse.go_up(&mut route);
        assert!(route.filters.is_empty());
        assert_eq!(browse.folder, "/work");
        browse.go_back(&mut route);
        assert_eq!(route.filters["Care"].as_deref(), Some("Review"));
        browse.go_up(&mut route);
        browse.go_up(&mut route);
        assert_eq!(browse.folder, "/");
    }

    fn node(id: usize, parent: Option<usize>, kind: VirtualNodeKind) -> VirtualNode {
        VirtualNode {
            id,
            parent,
            children: Vec::new(),
            label: String::new(),
            address: String::new(),
            size: 1,
            secondary_metric: 0.0,
            item_count: 1,
            kind,
            color_key: String::new(),
            path_hint: None,
            marks: BTreeMap::new(),
        }
    }

    #[test]
    fn a_folder_inside_a_group_in_the_chart_opens_with_that_mark() {
        let mut session = loaded();
        let bucket = VirtualNodeKind::DimensionBucket {
            dimension: "Care".into(),
            mark: Some("Review".into()),
        };
        let folder = VirtualNodeKind::Directory {
            path: "/work/app".into(),
        };
        let file = |path: &str| VirtualNodeKind::File { path: path.into() };
        session.browse.chart = Arc::new(VirtualTree {
            nodes: vec![
                node(0, None, VirtualNodeKind::Root),
                node(1, Some(0), bucket),
                node(2, Some(1), folder),
                node(3, Some(0), file("/work/b.txt")),
                node(4, Some(0), file("/work/deep/er.txt")),
            ],
            ..VirtualTree::clone(&nothing_drawn())
        });
        session.browse.open_in_chart(&mut session.route, 3);
        assert!(session.browse.selected.contains("/work/b.txt"));
        session.browse.open_in_chart(&mut session.route, 2);
        assert_eq!(session.browse.folder, "/work/app");
        assert_eq!(session.route.filters["Care"].as_deref(), Some("Review"));
        session.browse.go_back(&mut session.route);
        assert_eq!(session.browse.folder, "/work");
        assert!(session.route.filters.is_empty());
        session.browse.open_in_chart(&mut session.route, 4);
        assert_eq!(session.browse.folder, "/work/deep");
        assert!(session.browse.selected.contains("/work/deep/er.txt"));
    }

    #[test]
    fn two_hosts_never_share_a_chart_version() {
        let version = |label: &str| {
            let mut session = at("/work");
            let request = session.ask().unwrap();
            let chart = VirtualTree {
                nodes: vec![VirtualNode {
                    label: label.into(),
                    ..node(0, None, VirtualNodeKind::Root)
                }],
                ..VirtualTree::clone(&nothing_drawn())
            };
            let answer = BrowseReply {
                chart,
                ..reply("/work", Vec::new()).unwrap()
            };
            session.browse.receive(request.ticket, Ok(answer));
            session.browse.chart().1
        };
        assert_ne!(version("laptop"), version("server"));
    }

    #[test]
    fn a_range_extends_from_the_first_chosen_row() {
        let mut browse = loaded().browse;
        browse.select_only("/work/c.txt");
        browse.extend_to(3);
        assert_eq!(browse.selection().count(), 3);
        browse.extend_to(0);
        assert_eq!(browse.selection().count(), 2);
        browse.toggle_selected("/work/c.txt");
        assert_eq!(browse.selection().count(), 1);
    }

    #[test]
    fn access_only_reports_live_evidence_for_current_folder() {
        let mut s = loaded();
        assert_eq!(s.browse.folder_access(), Some(true));
        s.browse.gather = true;
        assert_eq!(s.browse.folder_access(), None);
        s.browse.gather = false;
        s.browse.open_folder(&s.route, "/work/private");
        assert_eq!(s.browse.folder_access(), None);
        let req = s.ask().unwrap();
        s.browse.receive(req.ticket, Err(ListError::Denied));
        assert_eq!(s.browse.folder_access(), Some(false));
        s.browse.open_folder(&s.route, "/old");
        let req = s.ask().unwrap();
        let mut saved = reply("/old", vec![]).unwrap();
        saved.source = RowSource::LastScan;
        s.browse.receive(req.ticket, Ok(saved));
        assert_eq!(s.browse.folder_access(), None);
    }

    #[test]
    fn item_dates_sort_newest_first_and_keep_unknown_last() {
        use crate::dates::DateColumn;
        let mut session = at("/work");
        let ticket = session.ask().unwrap().ticket;
        let rows = [
            ("old", 1_000_000_000),
            ("new", 1_700_000_000),
            ("missing", 0),
            ("invalid", i64::MAX),
        ]
        .map(|(name, seconds)| {
            let mut item = row(name, Some(1), None);
            if let BrowseRow::Item(item) = &mut item {
                item.entry.modified = seconds;
                item.entry.created = Some(seconds);
                item.entry.accessed = Some(seconds);
            }
            item
        });
        session.browse.receive(ticket, reply("/work", rows.into()));
        for column in DateColumn::ALL {
            session.browse.sort_by(BrowseColumn::Date(column));
            assert_eq!(session.names(), ["new", "old", "invalid", "missing"]);
            session.browse.sort_by(BrowseColumn::Date(column));
            assert_eq!(session.names(), ["old", "new", "invalid", "missing"]);
            assert_eq!(column.seconds(&BrowseRow::Group(group("sample"))), None);
        }
    }
}

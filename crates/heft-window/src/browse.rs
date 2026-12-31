mod rows;
use heft_application::{
    BrowseItem, BrowseReply, BrowseRequest, BrowseRow, Comparison, MarkGroup, Place,
    PreviewListings, RowSource,
};
use heft_core::HostId;
use heft_core::listing::{EntryKind, ListError};
use heft_core::tree::{DiskTree, VirtualNodeId, VirtualNodeKind, VirtualTree};
use heft_lenses::{LensEngine, LensRoute};
use rows::{Branch, RowIndex};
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
    Modified,
    Change,
    Lens(usize),
}

pub struct BrowseSource<'a> {
    pub sizes: Option<&'a Arc<DiskTree>>,
    pub before: Option<&'a Arc<DiskTree>>,
    pub is_saved: bool,
    pub preview: bool,
    pub lenses: &'a Arc<LensEngine>,
    pub knows_home: bool,
}

struct Asked {
    ticket: u64,
    place: Place,
    is_saved: bool,
    preview: Option<(Instant, Arc<PreviewListings>)>,
    sizes: Weak<DiskTree>,
    before: Weak<DiskTree>,
    lenses: Weak<LensEngine>,
    at: Instant,
    took: Option<Duration>,
    refresh: bool,
}

impl Asked {
    fn answered(&mut self) {
        let now = Instant::now();
        *self.took.get_or_insert(Duration::ZERO) += now - self.at;
        self.at = now;
    }
}

#[derive(Clone)]
struct Stop {
    place: Place,
    opened: Vec<OpenedGroup>,
}

#[derive(Clone)]
struct OpenedGroup {
    address: String,
    dimension: String,
    folder: String,
}

pub struct BrowseState {
    pub folder: String,
    pub gather: bool,
    pub show_hidden: bool,
    pub list_width: f32,
    pub query: String,
    pub sort: (BrowseColumn, bool),
    pub selected: BTreeSet<String>,
    pub cursor: Option<String>,
    pub address: Option<String>,
    scroll_to_cursor: bool,
    pub hovered: Option<u64>,
    lens_columns: Vec<String>,
    anchor: Option<String>,
    opened: Vec<OpenedGroup>,
    back: Vec<Stop>,
    forward: Vec<Stop>,
    rows: Vec<BrowseRow>,
    roots: Vec<usize>,
    filtered: Option<Vec<usize>>,
    expanded: Vec<Branch>,
    tree: Vec<RowIndex>,
    source: RowSource,
    chart: Arc<VirtualTree>,
    chart_version: u64,
    comparison: Option<Comparison>,
    change_shares: Option<Vec<f32>>,
    error: Option<ListError>,
    asked: Option<Asked>,
    ticket: u64,
    refusal: Option<(BTreeSet<String>, Option<String>)>,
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

pub(crate) fn new_chart_version() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Memory::Relaxed) + 1
}

impl BrowseState {
    pub fn new(folder: String) -> Self {
        Self {
            folder,
            gather: false,
            show_hidden: true,
            list_width: f32::INFINITY,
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
            roots: Vec::new(),
            filtered: None,
            expanded: Vec::new(),
            tree: Vec::new(),
            source: RowSource::Live,
            chart: nothing_drawn(),
            chart_version: 0,
            comparison: None,
            change_shares: None,
            error: None,
            asked: None,
            ticket: 0,
            refusal: None,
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

    pub fn comparison(&self) -> Option<&Comparison> {
        self.comparison.as_ref()
    }

    pub fn change_shares(&self) -> Option<&[f32]> {
        self.change_shares.as_deref()
    }

    pub fn put_changes_first(&mut self, compares: bool) {
        let is_first = self.sort.0 == BrowseColumn::Change;
        if compares != is_first {
            let column = if compares {
                BrowseColumn::Change
            } else {
                BrowseColumn::Size
            };
            self.sort = (column, true);
            self.arrange();
        }
    }

    pub fn waiting_for(&self) -> Option<Duration> {
        let asked = self.asked.as_ref().filter(|asked| asked.took.is_none())?;
        Some(asked.at.elapsed())
    }

    fn list(&self) -> &[usize] {
        self.filtered.as_deref().unwrap_or(&self.roots)
    }

    pub fn len(&self) -> usize {
        self.list().len()
    }

    pub fn shown(&self) -> impl Iterator<Item = &BrowseRow> {
        self.list().iter().map(|&index| &self.rows[index])
    }

    pub fn selection(&self) -> impl Iterator<Item = &BrowseRow> {
        self.visible_rows().items().filter(|row| {
            if !self.selected.contains(row.key()) {
                return false;
            }
            let mut key = row.key();
            while !self.expanded.is_empty()
                && let Some(parent) = parent_of(key)
            {
                if parent == self.folder {
                    break;
                }
                if self.selected.contains(parent) {
                    return false;
                }
                key = parent;
            }
            true
        })
    }

    pub fn refusal(&mut self, refuse: impl Fn(&BrowseItem) -> Option<String>) -> Option<String> {
        let known = self.refusal.take();
        let known = known.filter(|(selected, _)| *selected == self.selected);
        let known = known.unwrap_or_else(|| {
            let items = self.selection().filter_map(BrowseRow::item);
            (self.selected.clone(), items.into_iter().find_map(refuse))
        });
        self.refusal.insert(known).1.clone()
    }

    pub fn group_at_cursor(&self) -> Option<&MarkGroup> {
        let key = self.cursor.as_deref()?;
        self.rows.iter().find_map(|row| match row {
            BrowseRow::Group(group) if group.address == key => Some(group),
            _ => None,
        })
    }

    pub fn position(&self, key: &str) -> Option<usize> {
        self.shown().position(|row| row.key() == key)
    }

    pub fn gather_choice(
        &mut self,
        route: &LensRoute,
        sizes: Option<&Arc<DiskTree>>,
    ) -> Option<(&mut bool, bool)> {
        let is_narrowed = !route.filters.is_empty() && route.next_groups().next().is_none();
        let is_covered = sizes.is_some_and(|tree| tree.find_by_path(&self.folder).is_some());
        self.gather &= is_covered && is_narrowed;
        is_narrowed.then_some((&mut self.gather, is_covered))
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

    pub fn change_routes(&mut self, change: impl Fn(&mut LensRoute)) {
        for stop in self.back.iter_mut().chain(&mut self.forward) {
            change(&mut stop.place.route);
        }
    }

    pub fn rename_lens(&mut self, from: &str, to: &str) {
        let stops = self.back.iter_mut().chain(&mut self.forward);
        let opened = stops.flat_map(|stop| &mut stop.opened);
        for group in opened.chain(&mut self.opened) {
            if group.dimension == from {
                to.clone_into(&mut group.dimension);
            }
        }
    }

    pub fn open_folder(&mut self, route: &LensRoute, folder: &str) {
        if folder != self.folder {
            self.leave(route);
            self.gather = false;
            self.enter(folder.to_owned());
        }
    }

    pub fn open_group(&mut self, route: &mut LensRoute, group: &MarkGroup) {
        self.open_marks(
            route,
            [(
                group.dimension.as_str(),
                group.mark.as_deref(),
                group.address.as_str(),
            )],
        );
    }

    fn open_marks<'a>(
        &mut self,
        route: &mut LensRoute,
        marks: impl IntoIterator<Item = (&'a str, Option<&'a str>, &'a str)>,
    ) {
        self.leave(route);
        for (dimension, mark, address) in marks {
            route.narrow(dimension, mark);
            self.opened.push(OpenedGroup {
                address: address.to_owned(),
                dimension: dimension.to_owned(),
                folder: self.folder.clone(),
            });
        }
        self.enter(self.folder.clone());
    }

    pub fn open_address(&mut self, route: &mut LensRoute, address: &str) {
        if let Some(id) = self.chart.find_by_address(address) {
            self.open_in_chart(route, id);
        }
    }

    pub fn open_in_chart(&mut self, route: &mut LensRoute, id: VirtualNodeId) {
        let chart = self.chart.clone();
        let nodes = chart.path_to_root(id).into_iter();
        let nodes: Vec<_> = nodes.filter_map(|id| chart.get(id)).collect();
        let marks: Vec<_> = nodes
            .iter()
            .filter_map(|node| match &node.kind {
                VirtualNodeKind::DimensionBucket { dimension, mark } => {
                    Some((dimension.as_str(), mark.as_deref(), node.address.as_str()))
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

    pub fn can_go_up(&self, route: &LensRoute) -> bool {
        parent_of(&self.folder).is_some() || self.opened_here(route).is_some()
    }

    pub fn go_up(&mut self, route: &mut LensRoute) {
        if let Some(dimension) = self.opened_here(route).map(str::to_owned) {
            self.leave(route);
            route.filters.remove(&dimension);
            let address = self
                .opened
                .iter()
                .rev()
                .find(|g| g.dimension == dimension)
                .map(|g| g.address.clone());
            self.opened.retain(|group| group.dimension != dimension);
            self.enter(self.folder.clone());
            if let Some(key) = address {
                self.select_only(&key);
            }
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
        self.asked = None;
        self.rows.clear();
        self.roots.clear();
        self.filtered = None;
        self.clear_branches();
        self.scroll_to_cursor = true;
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
            let largest_first = matches!(
                column,
                BrowseColumn::Size | BrowseColumn::Modified | BrowseColumn::Change
            );
            (column, largest_first)
        };
        self.arrange();
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.cursor = None;
        self.anchor = None;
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
        let rows = self.visible_rows();
        let from = self
            .anchor
            .as_deref()
            .and_then(|key| rows.position(key))
            .unwrap_or(index);
        let range = from.min(index)..=from.max(index);
        let key = rows.row(index).key().to_owned();
        self.selected = rows.bulk_keys(range);
        self.cursor = Some(key);
        self.scroll_to_cursor = true;
    }

    pub fn select_all(&mut self) {
        let rows = self.visible_rows();
        self.selected = rows.bulk_keys(0..rows.len());
    }

    pub fn next_request(
        &mut self,
        host_id: &HostId,
        route: &LensRoute,
        evidence: &BrowseSource<'_>,
    ) -> Option<BrowseRequest> {
        let sizes = evidence.sizes.map(Arc::downgrade).unwrap_or_default();
        let before = evidence.before.map(Arc::downgrade).unwrap_or_default();
        let lenses = Arc::downgrade(evidence.lenses);
        let same = self.asked.as_ref().is_some_and(|asked| {
            asked.place.folder == self.folder
                && asked.place.route == *route
                && asked.place.gather == self.gather
                && asked.is_saved == evidence.is_saved
                && asked.preview.is_some() == evidence.preview
                && asked.before.ptr_eq(&before)
                && asked.lenses.ptr_eq(&lenses)
        });
        let refresh = self.asked.as_ref().is_some_and(|asked| asked.refresh);
        let changed = refresh
            || self
                .asked
                .as_ref()
                .is_some_and(|asked| !asked.sizes.ptr_eq(&sizes));
        let busy = self.waiting_for().is_some() || self.pending_branches();
        let place = if same
            && (!changed || ((evidence.preview || refresh) && busy))
            && self.next_refresh().is_none_or(|wait| !wait.is_zero())
        {
            self.asked.as_ref()?.took?;
            let folder = self.next_branch()?;
            self.asked.as_mut()?.at = Instant::now();
            Place {
                folder,
                route: route.clone(),
                gather: false,
            }
        } else {
            if self.gather {
                self.clear_branches();
            }
            self.ticket += 1;
            let place = self.stop(route).place;
            let preview = evidence.preview.then(|| {
                self.asked
                    .as_ref()
                    .and_then(|asked| asked.preview.clone())
                    .filter(|(at, _)| same && at.elapsed() < REFRESH_EVERY)
                    .unwrap_or_else(|| (Instant::now(), Arc::default()))
            });
            self.asked = Some(Asked {
                preview,
                ticket: self.ticket,
                place: place.clone(),
                is_saved: evidence.is_saved,
                sizes,
                before,
                lenses,
                at: Instant::now(),
                took: None,
                refresh: false,
            });
            place
        };
        Some(BrowseRequest {
            host_id: host_id.clone(),
            ticket: self.ticket,
            place,
            preview: self
                .asked
                .as_ref()?
                .preview
                .as_ref()
                .map(|(_, listings)| listings.clone()),
            sizes: evidence.sizes.cloned(),
            before: evidence.before.cloned(),
            is_saved: evidence.is_saved,
            lenses: evidence.lenses.clone(),
            knows_home: evidence.knows_home,
        })
    }

    pub fn refresh_after_reply(&mut self) {
        if let Some(asked) = &mut self.asked {
            asked.refresh = true;
        }
    }

    pub fn refresh_soon(&mut self) {
        self.asked = None;
    }

    pub fn next_refresh(&self) -> Option<Duration> {
        let asked = self.asked.as_ref()?;
        let took = asked.took?;
        if asked.is_saved || self.pending_branches() {
            return None;
        }
        let every = REFRESH_EVERY.max(took * REST_PER_ANSWER);
        Some(every.saturating_sub(asked.at.elapsed()))
    }

    pub fn receive(&mut self, ticket: u64, reply: Result<BrowseReply, ListError>) {
        let Some(asked) = self.asked.as_mut() else {
            return;
        };
        if ticket < asked.ticket {
            return;
        }
        if ticket > asked.ticket {
            self.receive_branch(ticket, reply);
            return;
        }
        asked.answered();
        let (chart, comparison) = match reply {
            Ok(reply) => {
                asked.place.folder.clone_from(&reply.folder);
                self.folder = reply.folder;
                self.source = reply.source;
                self.rows = reply.rows;
                self.error = None;
                (reply.chart, reply.comparison)
            }
            Err(error) => {
                self.error = Some(error);
                self.rows.clear();
                (VirtualTree::clone(&nothing_drawn()), None)
            }
        };
        if *self.chart != chart || self.comparison != comparison {
            self.change_shares = comparison.as_ref().map(|comparison| {
                let nodes = chart.nodes.iter().zip(&comparison.in_chart);
                nodes
                    .map(|(node, change)| change.share_of(node.size))
                    .collect()
            });
            self.comparison = comparison;
            self.chart = Arc::new(chart);
            self.chart_version = new_chart_version();
        }
        self.refresh_branches();
        self.arrange();
        self.retain_selection();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_core::listing::Entry;
    use heft_core::tree::VirtualNode;
    use heft_lenses::starter_config;
    use std::collections::BTreeMap;

    fn row(path: &str, bytes: Option<u64>, care: Option<&str>) -> BrowseRow {
        let marks = care.map(|mark| ("Care".to_owned(), mark.to_owned()));
        BrowseRow::Item(BrowseItem {
            entry: Entry {
                path: format!("/work/{path}"),
                name: path.rsplit('/').next().unwrap().into(),
                kind: EntryKind::File,
                bytes: bytes.unwrap_or(0),
                modified: 0,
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
            rows,
            chart: VirtualTree::clone(&nothing_drawn()),
            comparison: None,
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
                before: None,
                is_saved: false,
                preview: false,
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
    fn bulk_selection_skips_folders_shown_only_to_locate_a_search_match() {
        let mut session = at("/work");
        let root = session.ask().unwrap();
        let mut folder = row("alpha", None, None);
        if let BrowseRow::Item(item) = &mut folder {
            item.entry.kind = EntryKind::Folder;
        }
        session
            .browse
            .receive(root.ticket, reply("/work", vec![folder]));
        session.browse.toggle_folder("/work/alpha".into());
        let branch = session.ask().unwrap();
        let files = vec![
            row("alpha/report.bin", None, None),
            row("alpha/keep", None, None),
        ];
        let mut browse = session.browse;
        browse.receive(branch.ticket, reply("/work/alpha", files));
        browse.query = "report".into();
        browse.filter();

        let paths = |browse: &BrowseState| {
            browse
                .selection()
                .map(|row| row.key().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(browse.visible_rows().len(), 2);
        browse.select_all();
        assert_eq!(paths(&browse), ["/work/alpha/report.bin"]);
        browse.select_only("/work/alpha");
        browse.extend_to(1);
        assert_eq!(paths(&browse), ["/work/alpha/report.bin"]);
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
}

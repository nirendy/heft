use heft_core::HostId;
use heft_core::format::expand_home;
use heft_core::listing::{Entry, EntryKind, ListError, ListTarget};
use heft_core::tree::{
    DiskTree, NodeId, NodeKind, VirtualNode, VirtualNodeId, VirtualNodeKind, VirtualTree,
};
use heft_lenses::{LensEngine, LensMatches, LensRoute, passes};
use heft_remote::HostTransport;
use parking_lot::Mutex;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};

const MOST_PLACES: usize = 500;
const MOST_CHART_ITEMS: usize = 1_500;
const MOST_CHART_NODES: usize = 12_000;
const CHART_LEVELS: usize = 5;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub folder: String,
    pub route: LensRoute,
    pub gather: bool,
}

#[derive(Debug, Clone)]
pub struct BrowseRequest {
    pub host_id: HostId,
    pub ticket: u64,
    pub place: Place,
    pub sizes: Option<Arc<DiskTree>>,
    pub is_saved: bool,
    pub lenses: Arc<LensEngine>,
    pub knows_home: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseItem {
    pub entry: Entry,
    pub bytes: Option<u64>,
    pub marks: Arc<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkGroup {
    pub address: String,
    pub label: String,
    pub dimension: String,
    pub mark: Option<String>,
    pub bytes: u64,
    pub files: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowseRow {
    Group(MarkGroup),
    Item(BrowseItem),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowSource {
    Live,
    LastScan,
    Groups,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BrowseReply {
    pub folder: String,
    pub source: RowSource,
    pub matched_bytes: Option<u64>,
    pub rows: Vec<BrowseRow>,
    pub chart: VirtualTree,
}

impl BrowseRow {
    pub fn key(&self) -> &str {
        match self {
            Self::Group(group) => &group.address,
            Self::Item(item) => &item.entry.path,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Group(group) => &group.label,
            Self::Item(item) => &item.entry.name,
        }
    }

    pub fn bytes(&self) -> Option<u64> {
        match self {
            Self::Group(group) => Some(group.bytes),
            Self::Item(item) => item.bytes,
        }
    }

    pub fn item(&self) -> Option<&BrowseItem> {
        match self {
            Self::Group(_) => None,
            Self::Item(item) => Some(item),
        }
    }

    pub fn mark(&self, dimension: &str) -> Option<&str> {
        match self {
            Self::Group(group) if group.dimension == dimension => group.mark.as_deref(),
            Self::Group(_) => None,
            Self::Item(item) => item.marks.get(dimension).map(String::as_str),
        }
    }
}

#[derive(Default)]
pub(crate) struct BrowseCache {
    matches: Mutex<Option<Remembered<LensMatches>>>,
    groups: Mutex<Option<Remembered<VirtualTree>>>,
}

struct Remembered<T> {
    tree: Weak<DiskTree>,
    lenses: Weak<LensEngine>,
    place: Place,
    answer: Arc<T>,
}

impl<T> Remembered<T> {
    fn recall(
        slot: &Mutex<Option<Self>>,
        tree: &Arc<DiskTree>,
        lenses: &Arc<LensEngine>,
        place: Place,
        find: impl FnOnce() -> T,
    ) -> Arc<T> {
        let mut slot = slot.lock();
        let known = slot.as_ref().filter(|known| {
            known.tree.ptr_eq(&Arc::downgrade(tree))
                && known.lenses.ptr_eq(&Arc::downgrade(lenses))
                && known.place == place
        });
        if let Some(known) = known {
            return known.answer.clone();
        }
        let answer = Arc::new(find());
        *slot = Some(Self {
            tree: Arc::downgrade(tree),
            lenses: Arc::downgrade(lenses),
            place,
            answer: answer.clone(),
        });
        answer
    }
}

struct Scanned<'a> {
    tree: &'a Arc<DiskTree>,
    folder: NodeId,
    matches: Option<Arc<LensMatches>>,
}

impl Scanned<'_> {
    fn measure(&self, id: NodeId) -> u64 {
        match &self.matches {
            Some(matches) => matches.bytes(id),
            None => self.tree.get(id).allocated_size,
        }
    }

    fn describe(&self, id: NodeId) -> Entry {
        let node = self.tree.get(id);
        Entry {
            path: self.tree.full_path(id),
            name: node.name.clone(),
            kind: match node.kind {
                NodeKind::Dir | NodeKind::Mount => EntryKind::Folder,
                NodeKind::File => EntryKind::File,
                NodeKind::Link => EntryKind::Link { to_folder: false },
                NodeKind::SmallFiles => EntryKind::Other,
            },
            bytes: node.allocated_size,
            modified: node.mtime,
            created: None,
            accessed: None,
            identity: node.identity,
        }
    }
}

impl BrowseRequest {
    pub(crate) fn learn_home(&mut self, host: &dyn HostTransport) -> Option<String> {
        if self.knows_home {
            return None;
        }
        let home = host.list(&ListTarget::Paths(vec!["~".into()])).ok()?;
        let home = home.into_iter().next()?.path;
        self.place.folder = expand_home(&self.place.folder, &home);
        self.lenses = Arc::new(self.lenses.at_home(&home).ok()?);
        Some(home)
    }

    pub(crate) fn run(
        &self,
        host: &dyn HostTransport,
        cache: &BrowseCache,
    ) -> Result<BrowseReply, ListError> {
        let folder = self.place.folder.clone();
        if folder.starts_with('~') {
            return Err(ListError::Unavailable);
        }
        let scanned = self.sizes.as_ref().and_then(|tree| {
            Some(Scanned {
                folder: tree.find_by_path(&folder)?,
                tree,
                matches: None,
            })
        });
        let groups = self.place.route.next_groups().next().is_some();
        if let Some(scanned) = scanned.as_ref().filter(|_| groups) {
            return Ok(self.group(folder, scanned, cache));
        }
        let scanned = scanned.map(|scanned| Scanned {
            matches: self.matches(scanned.tree, cache),
            ..scanned
        });
        let (source, items) = self.items(host, &folder, scanned.as_ref())?;
        let chart = draw(&folder, &items, scanned.as_ref());
        Ok(BrowseReply {
            folder,
            source,
            matched_bytes: scanned
                .as_ref()
                .filter(|_| self.place.gather)
                .and_then(|s| s.matches.as_ref().map(|m| m.bytes(s.folder))),
            rows: items.into_iter().map(BrowseRow::Item).collect(),
            chart,
        })
    }

    fn matches(&self, tree: &Arc<DiskTree>, cache: &BrowseCache) -> Option<Arc<LensMatches>> {
        let filters = &self.place.route.filters;
        let place = Place {
            route: LensRoute {
                filters: filters.clone(),
                ..Default::default()
            },
            ..Default::default()
        };
        (!filters.is_empty()).then(|| {
            Remembered::recall(&cache.matches, tree, &self.lenses, place, || {
                self.lenses.find_matches(tree, filters)
            })
        })
    }

    fn group(&self, folder: String, scanned: &Scanned<'_>, cache: &BrowseCache) -> BrowseReply {
        let place = Place {
            folder: folder.clone(),
            route: self.place.route.still_to_group(),
            gather: false,
        };
        let route = place.route.clone();
        let chart = Remembered::recall(&cache.groups, scanned.tree, &self.lenses, place, || {
            let levels = CHART_LEVELS.saturating_sub(route.arrange.len()).max(1);
            let (tree, folder) = (scanned.tree, scanned.folder);
            let mut chart = self.lenses.project_folder(tree, folder, &route, levels);
            chart.nodes[0].label = tree.get(folder).name.clone();
            chart
        });
        let rows = chart
            .children_of(chart.root)
            .iter()
            .filter_map(|&id| {
                let node = &chart.nodes[id];
                let VirtualNodeKind::DimensionBucket { dimension, mark } = &node.kind else {
                    return None;
                };
                Some(BrowseRow::Group(MarkGroup {
                    address: node.address.clone(),
                    label: node.label.clone(),
                    dimension: dimension.clone(),
                    mark: mark.clone(),
                    bytes: node.size,
                    files: node.item_count,
                }))
            })
            .collect();
        BrowseReply {
            folder,
            source: RowSource::Groups,
            matched_bytes: None,
            rows,
            chart: VirtualTree::clone(&chart),
        }
    }

    fn items(
        &self,
        host: &dyn HostTransport,
        folder: &str,
        scanned: Option<&Scanned<'_>>,
    ) -> Result<(RowSource, Vec<BrowseItem>), ListError> {
        let gathered = scanned
            .filter(|_| self.place.gather)
            .and_then(|scanned| Some((scanned, scanned.matches.as_ref()?)));
        if let Some((scanned, matches)) = gathered {
            let ids = matches.places(scanned.tree, scanned.folder, MOST_PLACES);
            let describe = || ids.iter().map(|&id| scanned.describe(id)).collect();
            let paths = || ids.iter().map(|&id| scanned.tree.full_path(id)).collect();
            let (source, entries) = self.look(
                || host.list(&ListTarget::Paths(paths())),
                Some(&describe as &dyn Fn() -> Vec<Entry>),
            )?;
            let sizes: HashMap<String, u64> = ids
                .iter()
                .map(|&id| (scanned.tree.full_path(id), matches.bytes(id)))
                .collect();
            let items = entries.into_iter().map(|entry| BrowseItem {
                bytes: sizes.get(&entry.path).copied(),
                marks: Arc::new(self.lenses.classify_path(&entry.path)),
                entry,
            });
            return Ok((source, items.collect()));
        }

        let known: HashMap<&str, NodeId> = scanned
            .map(|scanned| {
                let children = scanned.tree.children(scanned.folder).into_iter();
                children
                    .map(|id| (scanned.tree.get(id).name.as_str(), id))
                    .collect()
            })
            .unwrap_or_default();
        let describe = || {
            let ids = known.values();
            scanned.map_or_else(Vec::new, |scanned| {
                ids.map(|&id| scanned.describe(id)).collect()
            })
        };
        let (source, entries) = self.look(
            || host.list(&ListTarget::Folder(folder.to_owned())),
            scanned.map(|_| &describe as &dyn Fn() -> Vec<Entry>),
        )?;
        let marks = self
            .lenses
            .classify_inside(folder, entries.iter().map(|entry| entry.path.as_str()));
        let filters = &self.place.route.filters;
        let items = entries.into_iter().zip(marks).filter_map(|(entry, marks)| {
            let passes = passes(filters, &marks);
            let id = known.get(entry.name.as_str()).copied();
            let scanned = scanned.zip(id);
            let bytes = match entry.kind {
                EntryKind::Folder => scanned.map(|(scanned, id)| scanned.measure(id)),
                EntryKind::File => {
                    let recorded = scanned.map(|(s, id)| s.tree.get(id)).filter(|node| {
                        node.kind == NodeKind::File
                            && entry.identity.is_some()
                            && node.identity == entry.identity
                    });
                    Some(recorded.map_or(entry.bytes, |node| node.allocated_size))
                }
                EntryKind::Other => Some(entry.bytes).filter(|&bytes| bytes > 0),
                EntryKind::Link { .. } => None,
            };
            let shown = if entry.kind == EntryKind::Folder {
                let is_empty = scanned.is_some_and(|(s, id)| s.tree.get(id).allocated_size == 0);
                filters.is_empty() || bytes != Some(0) || (passes && is_empty)
            } else {
                passes
            };
            shown.then_some(BrowseItem {
                entry,
                bytes,
                marks,
            })
        });
        Ok((source, items.collect()))
    }

    fn look(
        &self,
        live: impl FnOnce() -> Result<Vec<Entry>, ListError>,
        last_scan: Option<&dyn Fn() -> Vec<Entry>>,
    ) -> Result<(RowSource, Vec<Entry>), ListError> {
        if self.is_saved
            && let Some(last_scan) = last_scan
        {
            return Ok((RowSource::LastScan, last_scan()));
        }
        match (live(), last_scan) {
            (Ok(entries), _) => Ok((RowSource::Live, entries)),
            (Err(ListError::Unavailable | ListError::System(_)), Some(last_scan)) => {
                Ok((RowSource::LastScan, last_scan()))
            }
            (Err(error), _) => Err(error),
        }
    }
}

fn draw(folder: &str, items: &[BrowseItem], scanned: Option<&Scanned<'_>>) -> VirtualTree {
    let mut drawn: Vec<(&BrowseItem, u64)> = items
        .iter()
        .filter_map(|item| Some((item, item.bytes.filter(|&bytes| bytes > 0)?)))
        .collect();
    drawn.sort_by_key(|&(_, bytes)| Reverse(bytes));
    let total = drawn.iter().map(|(_, bytes)| bytes).sum();
    let smaller = drawn.split_off(drawn.len().min(MOST_CHART_ITEMS));

    let node = |id: VirtualNodeId, path: &str, label: &str, size, kind| VirtualNode {
        id,
        parent: (id > 0).then_some(0),
        children: Vec::new(),
        label: label.to_owned(),
        address: path.to_owned(),
        size,
        secondary_metric: 0.0,
        item_count: 1,
        path_hint: (kind != VirtualNodeKind::OtherFiles).then(|| path.to_owned()),
        kind,
        color_key: label.to_owned(),
        marks: BTreeMap::new(),
    };
    let is_folder = VirtualNodeKind::Directory {
        path: folder.to_owned(),
    };
    let name = folder.rsplit('/').next().filter(|name| !name.is_empty());
    let mut nodes = vec![node(0, folder, name.unwrap_or("/"), total, is_folder)];
    let mut inside = Vec::new();
    for (item, bytes) in &drawn {
        let id = nodes.len();
        let path = item.entry.path.clone();
        let kind = if item.entry.kind == EntryKind::Folder {
            let found = scanned.and_then(|scanned| scanned.tree.find_by_path(&path));
            inside.extend(found.map(|disk_id| (disk_id, id)));
            VirtualNodeKind::Directory { path }
        } else if item.entry.kind == EntryKind::Other {
            VirtualNodeKind::OtherFiles
        } else {
            VirtualNodeKind::File { path }
        };
        nodes.push(node(id, &item.entry.path, &item.entry.name, *bytes, kind));
        nodes[0].children.push(id);
    }
    if !smaller.is_empty() {
        let id = nodes.len();
        let bytes = smaller.iter().map(|(_, bytes)| bytes).sum();
        let label = format!("({} smaller items)", smaller.len());
        let address = format!("{}/{label}", folder.trim_end_matches('/'));
        nodes.push(node(
            id,
            &address,
            &label,
            bytes,
            VirtualNodeKind::OtherFiles,
        ));
        nodes[0].children.push(id);
    }
    let mut chart = VirtualTree {
        root: 0,
        nodes,
        unit_label: "Bytes".to_owned(),
        unit: Default::default(),
    };
    if let Some(scanned) = scanned {
        let measure = |id: NodeId| scanned.measure(id);
        chart.attach_disk(
            scanned.tree,
            &inside,
            CHART_LEVELS - 1,
            MOST_CHART_NODES,
            &measure,
        );
    }
    chart
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_lenses::starter_config;
    use heft_remote::{HostProfile, build_transport};
    use std::fs;

    struct Fixture {
        _dir: tempfile::TempDir,
        home: String,
        host: Arc<dyn HostTransport>,
        cache: BrowseCache,
        request: BrowseRequest,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for (path, size) in [
            ("repos/app/main.rs", 5_000),
            ("repos/app/target/app.o", 90_000),
            ("repos/site/index.html", 5_000),
            ("notes.txt", 5_000),
        ] {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, vec![7u8; size]).unwrap();
        }
        let tree = heft_scanner::scan_disk(&root, &Default::default(), Default::default()).unwrap();
        let home = root.to_string_lossy().into_owned();
        Fixture {
            _dir: dir,
            host: build_transport(&HostProfile::local()),
            cache: BrowseCache::default(),
            request: BrowseRequest {
                host_id: HostId::LOCAL,
                ticket: 1,
                place: Place {
                    folder: home.clone(),
                    ..Default::default()
                },
                is_saved: false,
                knows_home: true,
                sizes: Some(Arc::new(tree)),
                lenses: Arc::new(LensEngine::new(starter_config(&home)).unwrap()),
            },
            home,
        }
    }

    impl Fixture {
        fn reply(&self, request: &BrowseRequest) -> BrowseReply {
            request.run(self.host.as_ref(), &self.cache).unwrap()
        }

        fn names(&self, request: &BrowseRequest) -> Vec<String> {
            let rows = self.reply(request).rows;
            let mut names: Vec<_> = rows.iter().map(|row| row.name().to_owned()).collect();
            names.sort();
            names
        }

        fn at(&self, folder: &str) -> BrowseRequest {
            let mut request = self.request.clone();
            request.place.folder = format!("{}/{folder}", self.home);
            request
        }
    }

    fn only_regenerable(request: &mut BrowseRequest) {
        request.place.route.narrow("Care", Some("Regenerable"));
    }

    fn charted(reply: &BrowseReply) -> Vec<(&str, u64)> {
        let chart = &reply.chart;
        let children = chart.children_of(chart.root).iter();
        children
            .map(|&id| (chart.nodes[id].label.as_str(), chart.nodes[id].size))
            .collect()
    }

    #[test]
    fn new_files_show_up_live_next_to_scanned_sizes() {
        let test = fixture();
        fs::create_dir(format!("{}/fresh", test.home)).unwrap();
        fs::remove_file(format!("{}/notes.txt", test.home)).unwrap();
        assert_eq!(test.names(&test.request), ["fresh", "repos"]);
        let reply = test.reply(&test.request);
        assert_eq!(reply.source, RowSource::Live);
        for row in &reply.rows {
            assert_eq!(row.bytes().is_some(), row.name() == "repos");
        }
        assert_eq!(charted(&reply).len(), 1);
    }

    #[test]
    fn a_lens_filter_narrows_every_folder_on_the_way_down() {
        let test = fixture();
        for (folder, inside) in [
            ("", "repos"),
            ("repos", "app"),
            ("repos/app", "target"),
            ("repos/app/target", "app.o"),
        ] {
            let mut request = test.at(folder);
            request.place.folder = request.place.folder.trim_end_matches('/').to_owned();
            only_regenerable(&mut request);
            assert_eq!(test.names(&request), [inside]);
        }
        let mut request = test.request.clone();
        only_regenerable(&mut request);
        request.sizes = None;
        assert_eq!(test.names(&request), ["repos"]);
    }

    #[test]
    fn the_chart_and_the_rows_always_agree() {
        let test = fixture();
        let mut narrowed = test.at("repos");
        only_regenerable(&mut narrowed);
        for request in [test.request.clone(), test.at("repos"), narrowed] {
            let reply = test.reply(&request);
            let mut rows: Vec<_> = reply
                .rows
                .iter()
                .map(|row| (row.name(), row.bytes().unwrap()))
                .collect();
            rows.sort_by_key(|&(_, bytes)| Reverse(bytes));
            assert_eq!(charted(&reply), rows);
            let total: u64 = rows.iter().map(|(_, bytes)| bytes).sum();
            assert_eq!(reply.chart.nodes[0].size, total);
        }
    }

    #[test]
    fn opening_a_group_is_the_same_as_filtering_by_it() {
        let test = fixture();
        let mut request = test.at("repos");
        request.place.route.arrange = vec!["Care".into(), "Project".into()];
        let reply = test.reply(&request);
        assert_eq!(reply.source, RowSource::Groups);
        let BrowseRow::Group(group) = &reply.rows[0] else {
            panic!("expected a group");
        };
        assert_eq!(group.mark.as_deref(), Some("Regenerable"));
        let bytes = group.bytes;

        request
            .place
            .route
            .narrow(&group.dimension, group.mark.as_deref());
        assert_eq!(test.names(&request), ["app"]);
        assert_eq!(test.reply(&request).source, RowSource::Groups);
        request.place.route.narrow("Project", Some("app"));
        let reply = test.reply(&request);
        assert_eq!(reply.source, RowSource::Live);
        assert_eq!(charted(&reply), [("app", bytes)]);
    }

    #[test]
    fn gathering_lists_matching_places_that_still_exist() {
        let test = fixture();
        let mut request = test.request.clone();
        only_regenerable(&mut request);
        request.place.gather = true;
        let target = format!("{}/repos/app/target", test.home);
        let reply = test.reply(&request);
        assert_eq!(reply.rows.len(), 1);
        assert_eq!(reply.rows[0].key(), target);
        assert!(reply.rows[0].bytes().unwrap() >= 90_000);
        fs::remove_dir_all(&target).unwrap();
        assert!(test.names(&request).is_empty());
        request.is_saved = true;
        assert_eq!(test.names(&request), ["target"]);
    }

    #[test]
    fn rules_about_home_follow_the_home_of_the_host() {
        let test = fixture();
        let mut request = test.request.clone();
        request.lenses = Arc::new(request.lenses.at_home("/somewhere/else").unwrap());
        request.place.folder = "~".into();
        request.knows_home = false;
        let home = request.learn_home(test.host.as_ref()).unwrap();
        assert_eq!(request.place.folder, home);
        assert_eq!(request.lenses.config().home, home);
        assert!(test.request.clone().learn_home(&Offline).is_none());
    }

    struct Offline;

    impl HostTransport for Offline {
        fn ensure_agent(
            &self,
            _: &mut dyn FnMut(&str),
        ) -> anyhow::Result<heft_remote::AgentStatus> {
            anyhow::bail!("offline")
        }
        fn scan_disk(
            &self,
            _: &str,
            _: &heft_scanner::ScanOptions,
            _: Arc<heft_scanner::ScanProgress>,
            _: &mut dyn FnMut(u64, u64, &str),
            _: &(dyn Fn(DiskTree) + Send + Sync),
        ) -> anyhow::Result<heft_remote::ScanReport> {
            anyhow::bail!("offline")
        }
        fn poll_telemetry(
            &self,
            _: heft_core::resources::TelemetryDetail,
        ) -> anyhow::Result<heft_remote::TelemetryReport> {
            anyhow::bail!("offline")
        }
        fn find_dupes(&self, _: &str, _: u64) -> anyhow::Result<heft_core::dupes::DuplicateReport> {
            anyhow::bail!("offline")
        }
        fn execute(
            &self,
            _: heft_core::action::Action,
            _: &heft_core::action::ActionProgress,
        ) -> heft_core::action::ActionOutcome {
            Err(heft_core::action::ActionError::AgentRequired)
        }
    }

    #[test]
    fn a_host_that_does_not_answer_still_shows_its_last_scan() {
        let test = fixture();
        let reply = test.request.run(&Offline, &test.cache).unwrap();
        assert_eq!(reply.source, RowSource::LastScan);
        assert!(reply.rows.iter().any(|row| row.name() == "repos"));
        let mut unknown = test.request.clone();
        unknown.sizes = None;
        let failed = unknown.run(&Offline, &test.cache);
        assert_eq!(failed.err(), Some(ListError::Unavailable));
    }
    #[cfg(unix)]
    #[test]
    fn matching_allocation_counts_each_leaf_once_across_refreshes() {
        use heft_core::tree::{EntryStats, FileIdentity};
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let parent = root.join("conversations");
        let nested = parent.join("plugins");
        fs::create_dir_all(&nested).unwrap();
        let original = parent.join("log");
        let link = nested.join("link");
        let independent = nested.join("copy");
        let data = vec![37u8; 65536];
        fs::write(&original, &data).unwrap();
        fs::hard_link(&original, &link).unwrap();
        fs::write(&independent, &data).unwrap();
        let copies = vec![independent];
        #[cfg(target_os = "macos")]
        let copies = {
            let mut copies = copies;
            let clone = nested.join("clone");
            assert!(
                std::process::Command::new("/bin/cp")
                    .arg("-c")
                    .arg(&original)
                    .arg(&clone)
                    .status()
                    .unwrap()
                    .success()
            );
            copies.push(clone);
            copies
        };
        let empty = || EntryStats {
            logical_size: 0,
            allocated_size: 0,
            file_count: 0,
            mtime: 0,
        };
        let add = |tree: &mut DiskTree, dir, path: &std::path::Path, charged: bool| {
            let meta = fs::metadata(path).unwrap();
            let bytes = if charged { meta.blocks() * 512 } else { 0 };
            let id = tree.add_child(
                dir,
                path.file_name().unwrap().to_str().unwrap().into(),
                NodeKind::File,
                EntryStats {
                    logical_size: meta.len(),
                    allocated_size: bytes,
                    file_count: 1,
                    mtime: 0,
                },
            );
            tree.get_mut(id).identity = FileIdentity::observe(&meta);
            bytes
        };
        let home = root.to_str().unwrap();
        let mut tree = DiskTree::new(home);
        let top = tree.add_child(tree.root(), "conversations".into(), NodeKind::Dir, empty());
        let sub = tree.add_child(top, "plugins".into(), NodeKind::Dir, empty());
        let original_size = add(&mut tree, top, &original, true);
        add(&mut tree, sub, &link, false);
        let mut copies_size = 0;
        for path in &copies {
            assert_ne!(
                fs::metadata(path).unwrap().ino(),
                fs::metadata(&original).unwrap().ino()
            );
            copies_size += add(&mut tree, sub, path, true);
        }
        tree.finalize_sizes();
        let mut config = starter_config(home);
        let material = config
            .dimensions
            .iter_mut()
            .find(|dim| dim.dimension == "Material")
            .unwrap();
        material.marks = BTreeMap::from([(
            "Conversation".into(),
            vec!["~/conversations".into(), "~/conversations/plugins".into()],
        )]);
        let engine = Arc::new(LensEngine::new(config).unwrap());
        let mut route = LensRoute::default();
        route.narrow("Material", Some("Conversation"));
        let host = build_transport(&HostProfile::local());
        let assert_matches = |tree: &DiskTree| {
            let expected = original_size + copies_size;
            let audit = engine.audit_disk(tree);
            let marks = &audit
                .dimensions
                .iter()
                .find(|d| d.dimension == "Material")
                .unwrap()
                .mark_totals;
            assert_eq!(
                marks
                    .iter()
                    .find(|m| m.0.as_deref() == Some("Conversation"))
                    .unwrap()
                    .1,
                expected
            );
            let matches = engine.find_matches(tree, &route.filters);
            assert_eq!(matches.bytes(tree.root()), expected);
            let places = matches.places(tree, tree.root(), 500);
            assert_eq!(places.len(), 1);
            assert_eq!(tree.full_path(places[0]), parent.to_str().unwrap());
            let mut request = BrowseRequest {
                host_id: HostId::LOCAL,
                ticket: 1,
                place: Place {
                    folder: home.into(),
                    route: route.clone(),
                    gather: true,
                },
                sizes: Some(Arc::new(tree.clone())),
                lenses: engine.clone(),
                is_saved: false,
                knows_home: true,
            };
            let reply =
                |req: &BrowseRequest| req.run(host.as_ref(), &BrowseCache::default()).unwrap();
            let gathered = reply(&request);
            assert_eq!(gathered.matched_bytes, Some(expected));
            assert_eq!(
                gathered
                    .rows
                    .iter()
                    .filter_map(BrowseRow::bytes)
                    .sum::<u64>(),
                expected
            );
            request.place.gather = false;
            request.place.route = LensRoute {
                arrange: vec!["Material".into()],
                ..Default::default()
            };
            let grouped = reply(&request);
            assert_eq!(grouped.rows.len(), 1);
            assert_eq!(grouped.rows[0].bytes(), Some(expected));
            request.place.route = route.clone();
            request.place.folder = nested.to_str().unwrap().into();
            let listed = reply(&request);
            assert_eq!(
                listed.rows.iter().filter_map(BrowseRow::bytes).sum::<u64>(),
                copies_size
            );
        };
        assert_matches(&tree);
        let mut part = DiskTree::new(nested.to_str().unwrap());
        add(&mut part, 0, &link, true);
        for path in &copies {
            add(&mut part, 0, path, true);
        }
        part.finalize_sizes();
        assert!(tree.graft(&part));
        assert_eq!(tree.total_bytes(), original_size + copies_size);
        assert_matches(&tree);
        assert!(tree.graft(&part));
        assert_matches(&tree);
        let mut split = engine.config().clone();
        let dim = split
            .dimensions
            .iter_mut()
            .find(|d| d.dimension == "Material")
            .unwrap();
        dim.marks = BTreeMap::from([
            ("Conversation".into(), vec!["~/conversations".into()]),
            ("Plugin".into(), vec!["~/conversations/plugins".into()]),
        ]);
        let split = LensEngine::new(split).unwrap();
        let counts = |mark: &str| {
            let matches = split.find_matches(
                &tree,
                &BTreeMap::from([("Material".into(), Some(mark.into()))]),
            );
            let places = matches.places(&tree, tree.root(), 500);
            let sum = places.iter().map(|&id| matches.bytes(id)).sum::<u64>();
            assert_eq!(sum, matches.bytes(tree.root()));
            sum
        };
        assert_eq!(counts("Conversation"), original_size);
        assert_eq!(counts("Plugin"), copies_size);
    }

    #[test]
    fn item_dates_recorded_tree_never_substitutes_live_dates() {
        use heft_core::tree::EntryStats;
        let mut tree = DiskTree::new("/fixture");
        let folder = tree.add_child(
            tree.root(),
            "older".into(),
            NodeKind::Dir,
            EntryStats {
                logical_size: 0,
                allocated_size: 0,
                file_count: 0,
                mtime: 1000000000,
            },
        );
        tree.add_child(
            folder,
            "newer".into(),
            NodeKind::File,
            EntryStats {
                logical_size: 1,
                allocated_size: 1,
                file_count: 1,
                mtime: 1700000000,
            },
        );
        tree.finalize_sizes();
        let tree = Arc::new(tree);
        let scanned = Scanned {
            tree: &tree,
            folder: tree.root(),
            matches: None,
        };
        let entry = scanned.describe(folder);
        assert_eq!(entry.modified, 1000000000);
        assert_eq!((entry.accessed, entry.created), (None, None));
    }
}

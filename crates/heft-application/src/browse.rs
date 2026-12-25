use heft_core::HostId;
use heft_core::listing::{Entry, EntryKind, ListError, ListTarget};
use heft_core::tree::{DiskTree, NodeId};
use heft_lenses::{LensEngine, LensFilters, LensMatches, passes};
use heft_remote::HostTransport;
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};

const MOST_PLACES: usize = 500;

#[derive(Debug, Clone)]
pub struct BrowseRequest {
    pub host_id: HostId,
    pub ticket: u64,
    pub folder: String,
    pub filters: LensFilters,
    pub gather: bool,
    pub sizes: Option<Arc<DiskTree>>,
    pub lenses: Arc<LensEngine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseRow {
    pub entry: Entry,
    pub bytes: Option<u64>,
    pub marks: Arc<BTreeMap<String, String>>,
}

#[derive(Default)]
pub(crate) struct MatchCache(Mutex<Option<CachedMatches>>);

struct CachedMatches {
    tree: Weak<DiskTree>,
    lenses: Weak<LensEngine>,
    filters: LensFilters,
    found: Arc<LensMatches>,
}

impl MatchCache {
    fn get(&self, tree: &Arc<DiskTree>, request: &BrowseRequest) -> Arc<LensMatches> {
        let mut slot = self.0.lock();
        let is_current = |cached: &&CachedMatches| {
            cached.tree.ptr_eq(&Arc::downgrade(tree))
                && cached.lenses.ptr_eq(&Arc::downgrade(&request.lenses))
                && cached.filters == request.filters
        };
        if let Some(cached) = slot.as_ref().filter(is_current) {
            return cached.found.clone();
        }
        let found = Arc::new(request.lenses.find_matches(tree, &request.filters));
        *slot = Some(CachedMatches {
            tree: Arc::downgrade(tree),
            lenses: Arc::downgrade(&request.lenses),
            filters: request.filters.clone(),
            found: found.clone(),
        });
        found
    }
}

struct Sizes<'a> {
    tree: &'a DiskTree,
    matches: Option<Arc<LensMatches>>,
    known: HashMap<&'a str, NodeId>,
}

impl Sizes<'_> {
    fn of(&self, entry: &Entry) -> Option<u64> {
        let id = *self.known.get(entry.name.as_str())?;
        Some(match &self.matches {
            Some(matches) => matches.bytes(id),
            None => self.tree.get(id).allocated_size,
        })
    }

    fn is_empty(&self, entry: &Entry) -> bool {
        let id = self.known.get(entry.name.as_str());
        id.is_some_and(|&id| self.tree.get(id).allocated_size == 0)
    }
}

impl BrowseRequest {
    pub(crate) fn run(
        &self,
        host: &dyn HostTransport,
        cache: &MatchCache,
    ) -> Result<Vec<BrowseRow>, ListError> {
        let filtered = !self.filters.is_empty();
        let scanned = self
            .sizes
            .as_ref()
            .and_then(|tree| Some((tree, tree.find_by_path(&self.folder)?)));
        let matches = scanned
            .filter(|_| filtered)
            .map(|(tree, _)| cache.get(tree, self));
        if self.gather
            && let Some(((tree, folder), matches)) = scanned.zip(matches.as_ref())
        {
            return self.gather(host, tree, folder, matches);
        }

        let entries = host.list(&ListTarget::Folder(self.folder.clone()))?;
        let paths = entries.iter().map(|entry| entry.path.as_str());
        let marks = self.lenses.classify_inside(&self.folder, paths);
        let sizes = scanned.map(|(tree, folder)| Sizes {
            tree,
            matches,
            known: tree
                .children(folder)
                .into_iter()
                .map(|id| (tree.get(id).name.as_str(), id))
                .collect(),
        });
        Ok(entries
            .into_iter()
            .zip(marks)
            .filter_map(|(entry, marks)| {
                let passes = passes(&self.filters, &marks);
                if entry.kind != EntryKind::Folder {
                    let bytes = (entry.kind == EntryKind::File).then_some(entry.bytes);
                    return passes.then_some(BrowseRow {
                        entry,
                        bytes,
                        marks,
                    });
                }
                let bytes = sizes.as_ref().and_then(|sizes| sizes.of(&entry));
                let is_empty = sizes.as_ref().is_some_and(|sizes| sizes.is_empty(&entry));
                let holds_match = bytes != Some(0) || (passes && is_empty);
                (!filtered || holds_match).then_some(BrowseRow {
                    entry,
                    bytes,
                    marks,
                })
            })
            .collect())
    }

    fn gather(
        &self,
        host: &dyn HostTransport,
        tree: &DiskTree,
        folder: NodeId,
        matches: &LensMatches,
    ) -> Result<Vec<BrowseRow>, ListError> {
        let places: HashMap<String, u64> = matches
            .places(tree, folder, MOST_PLACES)
            .into_iter()
            .map(|id| (tree.full_path(id), matches.bytes(id)))
            .collect();
        let entries = host.list(&ListTarget::Paths(places.keys().cloned().collect()))?;
        Ok(entries
            .into_iter()
            .map(|entry| BrowseRow {
                bytes: places.get(&entry.path).copied(),
                marks: Arc::new(self.lenses.classify_path(&entry.path)),
                entry,
            })
            .collect())
    }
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
        cache: MatchCache,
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
            cache: MatchCache::default(),
            request: BrowseRequest {
                host_id: HostId::LOCAL,
                ticket: 1,
                folder: home.clone(),
                filters: LensFilters::new(),
                gather: false,
                sizes: Some(Arc::new(tree)),
                lenses: Arc::new(LensEngine::new(starter_config(&home)).unwrap()),
            },
            home,
        }
    }

    impl Fixture {
        fn names(&self, request: &BrowseRequest) -> Vec<String> {
            let rows = request.run(self.host.as_ref(), &self.cache).unwrap();
            let mut names: Vec<_> = rows.into_iter().map(|row| row.entry.name).collect();
            names.sort();
            names
        }
    }

    #[test]
    fn new_files_show_up_live_next_to_scanned_sizes() {
        let test = fixture();
        fs::create_dir(format!("{}/fresh", test.home)).unwrap();
        fs::remove_file(format!("{}/notes.txt", test.home)).unwrap();
        assert_eq!(test.names(&test.request), ["fresh", "repos"]);
        let rows = test.request.run(test.host.as_ref(), &test.cache).unwrap();
        for row in rows {
            assert_eq!(row.bytes.is_some(), row.entry.name == "repos");
        }
    }

    #[test]
    fn a_lens_filter_narrows_every_folder_on_the_way_down() {
        let test = fixture();
        let mut request = test.request.clone();
        request.filters = LensFilters::from([("Care".into(), Some("Regenerable".into()))]);
        assert_eq!(test.names(&request), ["repos"]);
        request.folder = format!("{}/repos", test.home);
        assert_eq!(test.names(&request), ["app"]);
        request.folder = format!("{}/repos/app", test.home);
        assert_eq!(test.names(&request), ["target"]);
        request.folder = format!("{}/repos/app/target", test.home);
        assert_eq!(test.names(&request), ["app.o"]);

        request.sizes = None;
        request.folder = test.home.clone();
        assert_eq!(test.names(&request), ["repos"]);
    }

    #[test]
    fn gathering_lists_matching_places_that_still_exist() {
        let test = fixture();
        let mut request = test.request.clone();
        request.filters = LensFilters::from([("Care".into(), Some("Regenerable".into()))]);
        request.gather = true;
        let rows = request.run(test.host.as_ref(), &test.cache).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].entry.path,
            format!("{}/repos/app/target", test.home)
        );
        assert!(rows[0].bytes.unwrap() >= 90_000);
        fs::remove_dir_all(&rows[0].entry.path).unwrap();
        assert!(test.names(&request).is_empty());
    }
}

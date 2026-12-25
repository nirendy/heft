use heft_application::{BrowseRequest, BrowseRow};
use heft_core::HostId;
use heft_core::listing::{EntryKind, ListError};
use heft_core::tree::DiskTree;
use heft_lenses::{LensEngine, LensFilters};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const REFRESH_EVERY: Duration = Duration::from_secs(2);
const DEFAULT_COLUMNS: [&str; 2] = ["Care", "Tool"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileColumn {
    Name,
    Size,
    Modified,
    Lens(usize),
}

struct Asked {
    folder: String,
    filters: LensFilters,
    gather: bool,
    sizes: Weak<DiskTree>,
    lenses: Weak<LensEngine>,
    at: Instant,
    answered: bool,
}

pub struct FilesState {
    pub folder: String,
    pub filters: LensFilters,
    pub gather: bool,
    pub show_hidden: bool,
    pub query: String,
    pub sort: (FileColumn, bool),
    pub lens_columns: Vec<String>,
    pub selected: BTreeSet<String>,
    pub cursor: Option<String>,
    pub address: Option<String>,
    pub scroll_to_cursor: bool,
    anchor: Option<String>,
    back: Vec<String>,
    forward: Vec<String>,
    rows: Vec<BrowseRow>,
    shown: Vec<usize>,
    error: Option<ListError>,
    asked: Option<Asked>,
    ticket: u64,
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

fn size_rank(row: &BrowseRow) -> u64 {
    let unknown = if row.entry.kind == EntryKind::Folder {
        u64::MAX
    } else {
        0
    };
    row.bytes.unwrap_or(unknown)
}

impl FilesState {
    pub fn new(folder: String) -> Self {
        Self {
            folder,
            filters: LensFilters::new(),
            gather: false,
            show_hidden: true,
            query: String::new(),
            sort: (FileColumn::Size, true),
            lens_columns: DEFAULT_COLUMNS.map(String::from).to_vec(),
            selected: BTreeSet::new(),
            cursor: None,
            address: None,
            scroll_to_cursor: false,
            anchor: None,
            back: Vec::new(),
            forward: Vec::new(),
            rows: Vec::new(),
            shown: Vec::new(),
            error: None,
            asked: None,
            ticket: 0,
        }
    }

    pub fn error(&self) -> Option<&ListError> {
        self.error.as_ref()
    }

    pub fn waiting_for(&self) -> Option<Duration> {
        let asked = self.asked.as_ref().filter(|asked| !asked.answered)?;
        Some(asked.at.elapsed())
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
        self.shown()
            .filter(|row| self.selected.contains(&row.entry.path))
    }

    pub fn position(&self, path: &str) -> Option<usize> {
        self.shown().position(|row| row.entry.path == path)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn open_folder(&mut self, folder: &str) {
        if folder != self.folder {
            self.back.push(self.folder.clone());
            self.forward.clear();
            self.enter(folder.to_owned());
        }
    }

    pub fn show(&mut self, path: &str) {
        self.filters.clear();
        self.gather = false;
        if let Some(parent) = parent_of(path) {
            self.open_folder(parent);
            self.query.clear();
            self.select_only(path);
            self.arrange();
        }
    }

    pub fn go_up(&mut self) {
        if let Some(parent) = parent_of(&self.folder).map(str::to_owned) {
            self.open_folder(&parent);
        }
    }

    pub fn go_back(&mut self) {
        if let Some(folder) = self.back.pop() {
            self.forward.push(self.folder.clone());
            self.enter(folder);
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(folder) = self.forward.pop() {
            self.back.push(self.folder.clone());
            self.enter(folder);
        }
    }

    fn enter(&mut self, folder: String) {
        let came_from = std::mem::replace(&mut self.folder, folder);
        self.rows.clear();
        self.shown.clear();
        self.error = None;
        self.query.clear();
        self.address = None;
        self.selected.clear();
        self.cursor = None;
        self.anchor = None;
        if let Some(child) = step_towards(&self.folder, &came_from) {
            self.select_only(&child);
        }
    }

    pub fn toggle_filter(&mut self, dimension: &str, mark: Option<&str>) {
        let mark = mark.map(str::to_owned);
        if self.filters.get(dimension) == Some(&mark) {
            self.filters.remove(dimension);
        } else {
            self.filters.insert(dimension.to_owned(), mark);
        }
        self.gather &= !self.filters.is_empty();
    }

    pub fn toggle_column(&mut self, dimension: &str) {
        match self.lens_columns.iter().position(|name| name == dimension) {
            Some(index) => {
                self.lens_columns.remove(index);
                if matches!(self.sort.0, FileColumn::Lens(_)) {
                    self.sort = (FileColumn::Size, true);
                }
            }
            None => self.lens_columns.push(dimension.to_owned()),
        }
        self.arrange();
    }

    pub fn sort_by(&mut self, column: FileColumn) {
        self.sort = if self.sort.0 == column {
            (column, !self.sort.1)
        } else {
            let largest_first = matches!(column, FileColumn::Size | FileColumn::Modified);
            (column, largest_first)
        };
        self.arrange();
    }

    pub fn select_only(&mut self, path: &str) {
        self.selected = BTreeSet::from([path.to_owned()]);
        self.cursor = Some(path.to_owned());
        self.anchor = self.cursor.clone();
        self.scroll_to_cursor = true;
    }

    pub fn toggle_selected(&mut self, path: &str) {
        if !self.selected.remove(path) {
            self.selected.insert(path.to_owned());
        }
        self.cursor = Some(path.to_owned());
        self.anchor = self.cursor.clone();
    }

    pub fn extend_to(&mut self, index: usize) {
        let from = self
            .anchor
            .as_deref()
            .and_then(|path| self.position(path))
            .unwrap_or(index);
        let range = from.min(index)..=from.max(index);
        self.selected = range.map(|i| self.row(i).entry.path.clone()).collect();
        self.cursor = Some(self.row(index).entry.path.clone());
        self.scroll_to_cursor = true;
    }

    pub fn select_all(&mut self) {
        self.selected = self.shown().map(|row| row.entry.path.clone()).collect();
    }

    pub fn next_request(
        &mut self,
        host_id: &HostId,
        sizes: Option<&Arc<DiskTree>>,
        lenses: &Arc<LensEngine>,
    ) -> Option<BrowseRequest> {
        let tree = sizes.map(Arc::downgrade).unwrap_or_default();
        let engine = Arc::downgrade(lenses);
        let settled = self.asked.as_ref().is_some_and(|asked| {
            asked.folder == self.folder
                && asked.filters == self.filters
                && asked.gather == self.gather
                && asked.sizes.ptr_eq(&tree)
                && asked.lenses.ptr_eq(&engine)
                && !(asked.answered && asked.at.elapsed() >= REFRESH_EVERY)
        });
        if settled {
            return None;
        }
        self.ticket += 1;
        self.asked = Some(Asked {
            folder: self.folder.clone(),
            filters: self.filters.clone(),
            gather: self.gather,
            sizes: tree,
            lenses: engine,
            at: Instant::now(),
            answered: false,
        });
        Some(BrowseRequest {
            host_id: host_id.clone(),
            ticket: self.ticket,
            folder: self.folder.clone(),
            filters: self.filters.clone(),
            gather: self.gather,
            sizes: sizes.cloned(),
            lenses: lenses.clone(),
        })
    }

    pub fn refresh_soon(&mut self) {
        self.asked = None;
    }

    pub fn next_refresh(&self) -> Option<Duration> {
        let asked = self.asked.as_ref().filter(|asked| asked.answered)?;
        Some(REFRESH_EVERY.saturating_sub(asked.at.elapsed()))
    }

    pub fn receive(&mut self, ticket: u64, rows: Result<Vec<BrowseRow>, ListError>) {
        let Some(asked) = self.asked.as_mut().filter(|_| ticket == self.ticket) else {
            return;
        };
        asked.answered = true;
        self.error = rows.as_ref().err().cloned();
        self.rows = rows.unwrap_or_default();
        self.arrange();
        let present: BTreeSet<&str> = self.rows.iter().map(|r| r.entry.path.as_str()).collect();
        self.selected.retain(|path| present.contains(path.as_str()));
    }

    pub fn arrange(&mut self) {
        let query = self.query.trim().to_lowercase();
        let (column, descending) = self.sort;
        let rows = &self.rows;
        self.shown = (0..rows.len())
            .filter(|&i| self.show_hidden || !rows[i].entry.is_hidden())
            .filter(|&i| query.is_empty() || rows[i].entry.name.to_lowercase().contains(&query))
            .collect();
        let dimension = match column {
            FileColumn::Lens(index) => self.lens_columns.get(index),
            _ => None,
        };
        let names: Vec<String> = rows.iter().map(|r| r.entry.name.to_lowercase()).collect();
        self.shown.sort_by(|&a, &b| {
            let (left, right) = (&rows[a], &rows[b]);
            let mark = |row: &BrowseRow| dimension.and_then(|name| row.marks.get(name).cloned());
            let order = match column {
                FileColumn::Name => names[a].cmp(&names[b]),
                FileColumn::Size => size_rank(left).cmp(&size_rank(right)),
                FileColumn::Modified => left.entry.modified.cmp(&right.entry.modified),
                FileColumn::Lens(_) => match (mark(left), mark(right)) {
                    (Some(left), Some(right)) => left.cmp(&right),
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
    use heft_core::listing::Entry;
    use heft_lenses::starter_config;
    use std::collections::BTreeMap;

    fn row(name: &str, bytes: Option<u64>, care: Option<&str>) -> BrowseRow {
        let marks = care.map(|mark| ("Care".to_owned(), mark.to_owned()));
        BrowseRow {
            entry: Entry {
                path: format!("/work/{name}"),
                name: name.into(),
                kind: EntryKind::File,
                bytes: bytes.unwrap_or(0),
                modified: 0,
                identity: None,
            },
            bytes,
            marks: Arc::new(marks.into_iter().collect::<BTreeMap<_, _>>()),
        }
    }

    fn engine() -> Arc<LensEngine> {
        Arc::new(LensEngine::new(starter_config("/work")).unwrap())
    }

    fn loaded() -> (FilesState, Arc<LensEngine>) {
        let lenses = engine();
        let mut files = FilesState::new("/work".into());
        let request = files.next_request(&HostId::LOCAL, None, &lenses).unwrap();
        let rows = vec![
            row("b.txt", Some(20), Some("Review")),
            row(".cache", Some(90), None),
            row("a.txt", None, Some("Important")),
            row("c.txt", Some(50), Some("Review")),
        ];
        files.receive(request.ticket, Ok(rows));
        (files, lenses)
    }

    fn names(files: &FilesState) -> Vec<&str> {
        files.shown().map(|row| row.entry.name.as_str()).collect()
    }

    #[test]
    fn rows_sort_by_size_name_and_mark() {
        let (mut files, _) = loaded();
        assert_eq!(names(&files), [".cache", "c.txt", "b.txt", "a.txt"]);
        files.sort_by(FileColumn::Lens(0));
        assert_eq!(names(&files), ["a.txt", "b.txt", "c.txt", ".cache"]);
        files.sort_by(FileColumn::Lens(0));
        assert_eq!(names(&files), ["b.txt", "c.txt", "a.txt", ".cache"]);
        files.show_hidden = false;
        files.sort_by(FileColumn::Name);
        assert_eq!(names(&files), ["a.txt", "b.txt", "c.txt"]);
        files.query = "B.".into();
        files.arrange();
        assert_eq!(names(&files), ["b.txt"]);
    }

    #[test]
    fn a_late_answer_for_a_folder_already_left_is_ignored() {
        let (mut files, lenses) = loaded();
        assert!(files.next_request(&HostId::LOCAL, None, &lenses).is_none());
        files.open_folder("/work/one");
        let first = files.next_request(&HostId::LOCAL, None, &lenses).unwrap();
        files.go_back();
        assert_eq!(files.cursor.as_deref(), Some("/work/one"));
        let second = files.next_request(&HostId::LOCAL, None, &lenses).unwrap();
        files.receive(first.ticket, Ok(vec![row("wrong", None, None)]));
        assert!(files.waiting_for().is_some() && files.len() == 0);
        files.receive(second.ticket, Ok(vec![row("right", None, None)]));
        assert_eq!(names(&files), ["right"]);
        assert!(files.selected.is_empty());
    }

    #[test]
    fn new_filters_and_new_rules_ask_again() {
        let (mut files, lenses) = loaded();
        files.toggle_filter("Care", Some("Review"));
        let request = files.next_request(&HostId::LOCAL, None, &lenses).unwrap();
        assert_eq!(request.filters["Care"].as_deref(), Some("Review"));
        assert!(files.next_request(&HostId::LOCAL, None, &lenses).is_none());
        assert!(
            files
                .next_request(&HostId::LOCAL, None, &engine())
                .is_some()
        );
        files.toggle_filter("Care", Some("Review"));
        assert!(files.filters.is_empty());
    }

    #[test]
    fn navigation_moves_between_parent_and_child() {
        let mut files = FilesState::new("/work/app/src".into());
        files.go_up();
        assert_eq!(files.folder, "/work/app");
        assert_eq!(files.cursor.as_deref(), Some("/work/app/src"));
        files.go_up();
        files.go_up();
        files.go_up();
        assert_eq!(files.folder, "/");
        assert_eq!(files.cursor.as_deref(), Some("/work"));
        files.show("/work/app/main.rs");
        assert_eq!(files.folder, "/work/app");
        assert!(files.selected.contains("/work/app/main.rs"));
        files.go_back();
        assert_eq!(files.folder, "/");
    }

    #[test]
    fn a_range_extends_from_the_first_chosen_row() {
        let (mut files, _) = loaded();
        files.select_only("/work/c.txt");
        files.extend_to(3);
        assert_eq!(files.selection().count(), 3);
        files.extend_to(0);
        assert_eq!(files.selection().count(), 2);
        files.toggle_selected("/work/c.txt");
        assert_eq!(files.selection().count(), 1);
    }
}

use crate::actions::refuse_protected;
use crate::copying::{Stop, copy_to_free_path, measure, problem};
use crate::free_path::{is_occupied, is_same_entry, rename_to_free_path};
use heft_core::action::{
    Action, ActionError, ActionOutcome, ActionProgress, ActionReport, FileTarget, Placement,
    PlacementChange, PlacementFailure, PlacementProblem, PlacementReport, PlacementSource,
    TransferMode,
};
use heft_core::safety::{Protection, is_exact_path, is_file_name};
use heft_core::tree::FileIdentity;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn preview(action: &Action) -> ActionOutcome {
    match action {
        Action::Rename { target, name } => {
            let to = Renaming::prepare(target, name)?.check();
            one(Some(target), to)
        }
        Action::CreateFolder { folder, name } => {
            let to = open_folder(folder, name)?.join(name);
            let to = free_path(to);
            one(None, to)
        }
        Action::Transfer {
            targets,
            folder,
            mode,
        } => {
            let transfer = Transfer::prepare(targets, folder, *mode)?;
            let mut report = Report::default();
            for target in targets {
                match transfer.check(target) {
                    Ok(to) => {
                        let from = target.path.clone();
                        let source = match mode {
                            TransferMode::Copy => PlacementSource::Copied(from),
                            TransferMode::Move if transfer.must_copy(target) => {
                                PlacementSource::MovedByCopy(from)
                            }
                            TransferMode::Move => PlacementSource::Relocated(from),
                        };
                        report.place(source, &to);
                    }
                    Err(failure) => report.failures.push(failure),
                }
            }
            report.finish((*mode).into())
        }
        Action::Remove { .. } | Action::Restore { .. } | Action::Signal { .. } => {
            Err(ActionError::Unconfirmed)
        }
    }
}

pub(crate) fn rename(target: &FileTarget, name: &str) -> ActionOutcome {
    let renaming = Renaming::prepare(target, name)?;
    let to = check_source(target)
        .map_err(|problem| failure(Path::new(&target.path), problem))
        .and_then(|()| move_entry(Path::new(&target.path), renaming.to));
    one(Some(target), to)
}

pub(crate) fn create_folder(folder: &str, name: &str) -> ActionOutcome {
    let to = open_folder(folder, name)?.join(name);
    let to = match fs::create_dir(&to) {
        Ok(()) => Ok(to),
        Err(error) => Err(failure(&to, problem(&error))),
    };
    one(None, to)
}

pub(crate) fn transfer(
    targets: &[FileTarget],
    folder: &str,
    mode: TransferMode,
    progress: &ActionProgress,
) -> ActionOutcome {
    let transfer = Transfer::prepare(targets, folder, mode)?;
    let mut report = Report::default();
    let mut ready = Vec::new();
    for target in targets {
        let checked = transfer.check(target).map_err(Halt::Failed);
        let measured = checked.and_then(|to| {
            let copies = transfer.must_copy(target);
            if copies {
                measure(Path::new(&target.path), progress).map_err(Halt::from)?;
            }
            Ok((target, to, copies))
        });
        match measured {
            Ok(item) => ready.push(item),
            Err(Halt::Failed(failure)) => report.failures.push(failure),
            Err(Halt::Cancelled) => report.cancelled = true,
        }
    }
    for (target, to, copies) in ready {
        if report.cancelled || progress.is_cancelled() {
            report.cancelled = true;
            break;
        }
        transfer.run(target, &to, copies, progress, &mut report);
    }
    report.finish(mode.into())
}

fn one(from: Option<&FileTarget>, result: Result<PathBuf, PlacementFailure>) -> ActionOutcome {
    let mut report = Report::default();
    let (change, source) = match from {
        Some(target) => (
            PlacementChange::Renamed,
            PlacementSource::Relocated(target.path.clone()),
        ),
        None => (PlacementChange::FolderCreated, PlacementSource::NewFolder),
    };
    match result {
        Ok(to) => report.place(source, &to),
        Err(failure) => report.failures.push(failure),
    }
    report.finish(change)
}

enum Halt {
    Cancelled,
    Failed(PlacementFailure),
}

impl From<Stop> for Halt {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Cancelled => Self::Cancelled,
            Stop::Failed { path, problem } => Self::Failed(failure(&path, problem)),
        }
    }
}

#[derive(Default)]
struct Report {
    placed: Vec<Placement>,
    failures: Vec<PlacementFailure>,
    cancelled: bool,
}

impl Report {
    fn place(&mut self, source: PlacementSource, to: &Path) {
        self.placed.push(Placement {
            source,
            to: to.to_string_lossy().into_owned(),
        });
    }

    fn finish(self, change: PlacementChange) -> ActionOutcome {
        PlacementReport::new(change, self.placed, self.failures, self.cancelled)
            .map(ActionReport::Placed)
            .map_err(|_| ActionError::Unconfirmed)
    }
}

struct Renaming<'a> {
    target: &'a FileTarget,
    to: PathBuf,
}

impl<'a> Renaming<'a> {
    fn prepare(target: &'a FileTarget, name: &str) -> Result<Self, ActionError> {
        check_name(name)?;
        refuse_protected(std::iter::once(target.path.as_str()))?;
        let to = Path::new(&target.path).with_file_name(name);
        Ok(Self { target, to })
    }

    fn check(self) -> Result<PathBuf, PlacementFailure> {
        let from = Path::new(&self.target.path);
        check_source(self.target).map_err(|problem| failure(from, problem))?;
        if is_same_entry(from, &self.to).unwrap_or(false) {
            Ok(self.to)
        } else {
            free_path(self.to)
        }
    }
}

struct Transfer {
    folder: PathBuf,
    folder_identity: Option<FileIdentity>,
    mode: TransferMode,
}

impl Transfer {
    fn prepare(
        targets: &[FileTarget],
        folder: &str,
        mode: TransferMode,
    ) -> Result<Self, ActionError> {
        if targets.is_empty() {
            return Err(ActionError::EmptySelection);
        }
        let mut paths = targets.iter().map(|target| target.path.as_str());
        match mode {
            TransferMode::Move => refuse_protected(paths)?,
            TransferMode::Copy => paths.try_for_each(check_exact)?,
        }
        let folder = real_folder(folder)?;
        Ok(Self {
            folder_identity: identity(&folder),
            folder,
            mode,
        })
    }

    fn check(&self, target: &FileTarget) -> Result<PathBuf, PlacementFailure> {
        let from = Path::new(&target.path);
        check_source(target).map_err(|problem| failure(from, problem))?;
        let name = from
            .file_name()
            .ok_or_else(|| failure(from, PlacementProblem::Changed))?;
        let to = self.folder.join(name);
        let is_here = from
            .parent()
            .and_then(identity)
            .zip(self.folder_identity)
            .is_some_and(|(parent, folder)| parent.same_file(folder));
        if is_here && self.mode == TransferMode::Move {
            return Err(failure(from, PlacementProblem::AlreadyThere));
        }
        let mut above = self.folder.ancestors().filter_map(identity);
        if above.any(|folder| folder.same_file(target.identity)) {
            return Err(failure(from, PlacementProblem::InsideItself));
        }
        free_path(to)
    }

    fn must_copy(&self, target: &FileTarget) -> bool {
        let on_same_disk = |folder: FileIdentity| folder.same_device(target.identity);
        self.mode == TransferMode::Copy || !self.folder_identity.is_some_and(on_same_disk)
    }

    fn run(
        &self,
        target: &FileTarget,
        to: &Path,
        measured: bool,
        progress: &ActionProgress,
        report: &mut Report,
    ) {
        let from = Path::new(&target.path);
        if let Err(problem) = check_source(target) {
            report.failures.push(failure(from, problem));
            return;
        }
        if !measured {
            match rename_to_free_path(from, to) {
                Ok(()) => return report.place(PlacementSource::Relocated(target.path.clone()), to),
                Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {}
                Err(error) => {
                    let path = if is_occupied(&error) { to } else { from };
                    return report.failures.push(failure(path, problem(&error)));
                }
            }
            match measure(from, progress).map_err(Halt::from) {
                Ok(()) => {}
                Err(Halt::Cancelled) => return report.cancelled = true,
                Err(Halt::Failed(failure)) => return report.failures.push(failure),
            }
        }
        match copy_to_free_path(from, to, self.mode, progress) {
            Ok(originals) => {
                let from = target.path.clone();
                let source = match self.mode {
                    TransferMode::Copy => PlacementSource::Copied(from),
                    TransferMode::Move => match originals.remove(&self.folder) {
                        None => PlacementSource::MovedByCopy(from),
                        Some(path) => {
                            report
                                .failures
                                .push(failure(&path, PlacementProblem::OriginalLeft));
                            PlacementSource::OriginalLeft(from)
                        }
                    },
                };
                report.place(source, to);
            }
            Err(unfinished) => {
                match unfinished.stop.into() {
                    Halt::Cancelled => report.cancelled = true,
                    Halt::Failed(failure) => report.failures.push(failure),
                }
                let partial = unfinished.partial;
                let left = partial.map(|path| failure(&path, PlacementProblem::PartialLeft));
                report.failures.extend(left);
            }
        }
    }
}

fn failure(path: &Path, problem: PlacementProblem) -> PlacementFailure {
    PlacementFailure {
        path: path.to_string_lossy().into_owned(),
        problem,
    }
}

fn identity(path: &Path) -> Option<FileIdentity> {
    FileIdentity::observe_or_link(&fs::symlink_metadata(path).ok()?)
}

fn check_exact(path: &str) -> Result<(), ActionError> {
    if is_exact_path(path) {
        return Ok(());
    }
    Err(ActionError::BlockedPath {
        path: path.to_owned(),
        reason: Protection::AmbiguousPath,
    })
}

fn check_name(name: &str) -> Result<(), ActionError> {
    if is_file_name(name) {
        return Ok(());
    }
    Err(ActionError::InvalidName {
        name: name.to_owned(),
    })
}

fn open_folder(folder: &str, name: &str) -> Result<PathBuf, ActionError> {
    check_name(name)?;
    real_folder(folder)
}

fn real_folder(path: &str) -> Result<PathBuf, ActionError> {
    check_exact(path)?;
    fs::canonicalize(path)
        .ok()
        .filter(|folder| folder.is_dir())
        .ok_or_else(|| ActionError::NoFolder {
            path: path.to_owned(),
        })
}

fn check_source(target: &FileTarget) -> Result<(), PlacementProblem> {
    let path = Path::new(&target.path);
    let folder = path.parent().ok_or(PlacementProblem::Changed)?;
    let real = fs::canonicalize(folder).map_err(|error| problem(&error))?;
    if real.as_os_str() != folder.as_os_str() {
        return Err(PlacementProblem::Redirected);
    }
    let meta = fs::symlink_metadata(path).map_err(|error| problem(&error))?;
    if FileIdentity::observe_or_link(&meta) == Some(target.identity) {
        Ok(())
    } else {
        Err(PlacementProblem::Changed)
    }
}

fn free_path(to: PathBuf) -> Result<PathBuf, PlacementFailure> {
    match fs::symlink_metadata(&to) {
        Ok(_) => Err(failure(&to, PlacementProblem::Occupied)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(to),
        Err(error) => Err(failure(&to, problem(&error))),
    }
}

fn move_entry(from: &Path, to: PathBuf) -> Result<PathBuf, PlacementFailure> {
    match rename_to_free_path(from, &to) {
        Ok(()) => Ok(to),
        Err(error) if is_occupied(&error) => Err(failure(&to, PlacementProblem::Occupied)),
        Err(error) => Err(failure(from, problem(&error))),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            Self::inside(&std::env::temp_dir())
        }

        fn inside(folder: &Path) -> Self {
            let dir = tempfile::tempdir_in(folder).unwrap();
            let root = dir.path().canonicalize().unwrap();
            Self { _dir: dir, root }
        }

        fn at(&self, name: &str) -> PathBuf {
            self.root.join(name)
        }

        fn text(&self, name: &str) -> String {
            self.at(name).to_str().unwrap().to_owned()
        }

        fn file(&self, name: &str, content: &str) -> FileTarget {
            fs::write(self.at(name), content).unwrap();
            self.target(name)
        }

        fn folder(&self, name: &str) {
            fs::create_dir_all(self.at(name)).unwrap();
        }

        fn target(&self, name: &str) -> FileTarget {
            FileTarget {
                path: self.text(name),
                identity: identity(&self.at(name)).unwrap(),
            }
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.at(name)).unwrap()
        }

        fn names(&self, folder: &str) -> Vec<String> {
            let entries = fs::read_dir(self.at(folder)).unwrap();
            let mut names: Vec<_> = entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    struct Placed {
        to: Vec<String>,
        problems: Vec<(String, PlacementProblem)>,
        cancelled: bool,
    }

    fn placed(outcome: ActionOutcome) -> Placed {
        let ActionReport::Placed(report) = outcome.unwrap() else {
            panic!("expected placements")
        };
        Placed {
            to: report.placed().iter().map(|item| item.to.clone()).collect(),
            problems: report
                .failures()
                .iter()
                .map(|failed| (failed.path.clone(), failed.problem.clone()))
                .collect(),
            cancelled: report.cancelled(),
        }
    }

    fn send(targets: &[FileTarget], folder: &str, mode: TransferMode) -> Placed {
        placed(transfer(targets, folder, mode, &ActionProgress::new()))
    }

    fn move_by_copying(from: &FileTarget, folder: &str) -> ActionReport {
        let targets = std::slice::from_ref(from);
        let transfer = Transfer::prepare(targets, folder, TransferMode::Move).unwrap();
        let to = transfer.check(from).unwrap();
        let mut report = Report::default();
        transfer.run(from, &to, true, &ActionProgress::new(), &mut report);
        report.finish(PlacementChange::Moved).unwrap()
    }

    #[test]
    fn renaming_and_new_folders_never_replace_anything() {
        let dir = Fixture::new();
        let note = dir.file("note", "mine");
        dir.file("taken", "theirs");
        let blocked = placed(rename(&note, "taken"));
        assert_eq!(
            blocked.problems,
            [(dir.text("taken"), PlacementProblem::Occupied)]
        );
        assert_eq!(
            (dir.read("note"), dir.read("taken")),
            ("mine".into(), "theirs".into())
        );
        for name in ["", "..", "a/b"] {
            let refused = rename(&note, name);
            assert!(matches!(refused, Err(ActionError::InvalidName { .. })));
            let refused = create_folder(&dir.text(""), name);
            assert!(matches!(refused, Err(ActionError::InvalidName { .. })));
        }
        assert_eq!(placed(rename(&note, "renamed")).to, [dir.text("renamed")]);
        assert_eq!(dir.names(""), ["renamed", "taken"]);

        let root = dir.root.to_str().unwrap();
        assert_eq!(placed(create_folder(root, "new")).to, [dir.text("new")]);
        for name in ["new", "taken"] {
            let clash = placed(create_folder(root, name));
            assert_eq!(
                clash.problems,
                [(dir.text(name), PlacementProblem::Occupied)]
            );
        }
        let gone = create_folder(&dir.text("gone"), "new");
        assert!(matches!(gone, Err(ActionError::NoFolder { .. })));
    }

    #[test]
    fn a_replaced_redirected_or_protected_item_stays_where_it_is() {
        let dir = Fixture::new();
        dir.folder("real");
        dir.folder("into");
        let note = dir.file("real/note", "approved");
        fs::rename(dir.at("real/note"), dir.at("old")).unwrap();
        dir.file("real/note", "replacement");
        let into = dir.text("into");
        for mode in [TransferMode::Copy, TransferMode::Move] {
            let refused = send(std::slice::from_ref(&note), &into, mode);
            assert_eq!(refused.problems[0].1, PlacementProblem::Changed);
        }
        assert_eq!(
            placed(rename(&note, "x")).problems[0].1,
            PlacementProblem::Changed
        );

        symlink(dir.at("real"), dir.at("alias")).unwrap();
        let through_link = dir.target("alias/note");
        let refused = send(
            std::slice::from_ref(&through_link),
            &into,
            TransferMode::Move,
        );
        assert_eq!(refused.problems[0].1, PlacementProblem::Redirected);
        assert_eq!(dir.read("real/note"), "replacement");
        assert!(dir.names("into").is_empty());

        let home = dirs::home_dir().unwrap();
        let protected = FileTarget {
            path: home.to_str().unwrap().to_owned(),
            identity: identity(&home).unwrap(),
        };
        let blocked = |outcome: ActionOutcome| {
            assert!(matches!(outcome, Err(ActionError::BlockedPath { .. })));
        };
        blocked(preview(&Action::Rename {
            target: protected.clone(),
            name: "x".into(),
        }));
        blocked(preview(&Action::Transfer {
            targets: vec![protected],
            folder: into,
            mode: TransferMode::Move,
        }));
    }

    #[test]
    fn a_copy_keeps_links_permissions_dates_and_shared_content() {
        let dir = Fixture::new();
        dir.folder("from/inner");
        dir.folder("into");
        dir.file("outside", "outside");
        dir.file("from/inner/script", "run");
        dir.file("from/empty", "");
        fs::hard_link(dir.at("from/inner/script"), dir.at("from/shared")).unwrap();
        symlink(dir.at("outside"), dir.at("from/link")).unwrap();
        symlink("inner", dir.at("from/relative")).unwrap();
        symlink("nowhere", dir.at("from/broken")).unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        for name in ["from/inner/script", "from/inner"] {
            fs::File::open(dir.at(name))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let allow = |name: &str, mode| {
            fs::set_permissions(dir.at(name), fs::Permissions::from_mode(mode)).unwrap();
        };
        allow("from/inner/script", 0o4751);
        allow("from/inner", 0o555);

        let progress = ActionProgress::new();
        let into = dir.text("into");
        let copied = placed(transfer(
            &[dir.target("from")],
            &into,
            TransferMode::Copy,
            &progress,
        ));
        assert_eq!(copied.to, [dir.text("into/from")]);
        assert!(copied.problems.is_empty() && !copied.cancelled);
        let amount = progress.amount();
        assert_eq!((amount.files, amount.bytes), (3, 6));
        assert_eq!((amount.total_files, amount.total_bytes), (3, 6));
        assert_eq!(dir.names("into"), ["from"]);
        assert_eq!(dir.names("into/from"), dir.names("from"));
        assert_eq!(dir.read("into/from/inner/script"), "run");
        let meta = |name: &str| fs::symlink_metadata(dir.at(name)).unwrap();
        assert_eq!(meta("into/from/inner/script").mode() & 0o7777, 0o751);
        assert_eq!(meta("into/from/inner").mode() & 0o7777, 0o555);
        assert_eq!(meta("into/from/inner").modified().unwrap(), old);
        assert_eq!(meta("into/from/inner/script").modified().unwrap(), old);
        assert_eq!(
            meta("into/from/inner/script").ino(),
            meta("into/from/shared").ino()
        );
        assert_ne!(meta("into/from/shared").ino(), meta("from/shared").ino());
        let leads_to = |name: &str| fs::read_link(dir.at(name)).unwrap();
        assert_eq!(leads_to("into/from/link"), dir.at("outside"));
        assert_eq!(leads_to("into/from/relative"), Path::new("inner"));
        assert_eq!(leads_to("into/from/broken"), Path::new("nowhere"));

        let link = send(&[dir.target("from/link")], &into, TransferMode::Move);
        assert_eq!(link.to, [dir.text("into/link")]);
        assert_eq!(leads_to("into/link"), dir.at("outside"));
        assert_eq!(dir.read("outside"), "outside");
        allow("from/inner", 0o755);
        allow("into/from/inner", 0o755);
    }

    #[test]
    fn a_clash_keeps_both_sides_and_the_other_items_go_on() {
        let dir = Fixture::new();
        dir.folder("into/album");
        dir.folder("album");
        dir.file("album/new", "mine");
        dir.file("into/album/old", "theirs");
        let free = dir.file("free", "free");
        for mode in [TransferMode::Copy, TransferMode::Move] {
            let sent = send(
                &[dir.target("album"), free.clone()],
                &dir.text("into"),
                mode,
            );
            assert_eq!(
                sent.problems[0],
                (dir.text("into/album"), PlacementProblem::Occupied)
            );
            assert_eq!(dir.names("album"), ["new"]);
            assert_eq!(dir.names("into/album"), ["old"]);
            if mode == TransferMode::Copy {
                assert_eq!(sent.to, [dir.text("into/free")]);
                fs::remove_file(dir.at("into/free")).unwrap();
            }
        }
        assert_eq!(dir.names(""), ["album", "into"]);
    }

    #[test]
    fn a_folder_never_goes_inside_itself() {
        let dir = Fixture::new();
        dir.folder("outer/inner");
        symlink(dir.at("outer/inner"), dir.at("shortcut")).unwrap();
        for mode in [TransferMode::Copy, TransferMode::Move] {
            for into in ["outer", "outer/inner", "shortcut"] {
                let sent = send(&[dir.target("outer")], &dir.text(into), mode);
                assert_eq!(sent.problems[0].1, PlacementProblem::InsideItself, "{into}");
            }
        }
        let root = dir.root.to_str().unwrap();
        let here = send(&[dir.target("outer")], root, TransferMode::Move);
        assert_eq!(here.problems[0].1, PlacementProblem::AlreadyThere);
        let here = send(&[dir.target("outer")], root, TransferMode::Copy);
        assert_eq!(here.problems[0].1, PlacementProblem::Occupied);
        assert_eq!(dir.names(""), ["outer", "shortcut"]);
        assert_eq!(dir.names("outer"), ["inner"]);
    }

    #[test]
    fn a_failed_copy_leaves_nothing_behind() {
        let dir = Fixture::new();
        dir.folder("from/locked");
        dir.folder("into");
        dir.file("from/locked/first", "first");
        let pipe = std::ffi::CString::new(dir.text("from/pipe")).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        let from = dir.target("from");
        let sent = send(
            std::slice::from_ref(&from),
            &dir.text("into"),
            TransferMode::Move,
        );
        assert!(!sent.to.is_empty(), "a plain move keeps special files");
        let from = dir.target("into/from");
        dir.folder("again");
        let read_only = fs::Permissions::from_mode(0o555);
        fs::set_permissions(dir.at("into/from/locked"), read_only).unwrap();
        for mode in [TransferMode::Copy, TransferMode::Move] {
            let copied = copy_to_free_path(
                Path::new(&from.path),
                &dir.at("again/from"),
                mode,
                &ActionProgress::new(),
            );
            let Err(unfinished) = copied else {
                panic!("copied a pipe")
            };
            let expected = Stop::at(&dir.at("into/from/pipe"), PlacementProblem::SpecialFile);
            assert_eq!(unfinished.stop, expected);
            assert_eq!(unfinished.partial, None);
        }
        let early = send(
            std::slice::from_ref(&from),
            &dir.text("again"),
            TransferMode::Copy,
        );
        assert_eq!(early.problems[0].1, PlacementProblem::SpecialFile);
        assert!(dir.names("again").is_empty());
        assert_eq!(dir.read("into/from/locked/first"), "first");
        let writable = fs::Permissions::from_mode(0o755);
        fs::set_permissions(dir.at("into/from/locked"), writable).unwrap();
    }

    #[test]
    fn cancelling_halfway_removes_the_unfinished_copy_and_keeps_the_original() {
        const FILES: usize = 3_000;
        let dir = Fixture::new();
        dir.folder("from");
        dir.folder("into");
        for index in 0..FILES {
            fs::write(dir.at(&format!("from/{index}")), b"data").unwrap();
        }
        let progress = Arc::new(ActionProgress::new());
        let (targets, into) = ([dir.target("from")], dir.text("into"));
        let copying = {
            let progress = progress.clone();
            std::thread::spawn(move || transfer(&targets, &into, TransferMode::Copy, &progress))
        };
        while progress.amount().files < 20 {
            std::thread::yield_now();
        }
        let seen = dir.names("into");
        assert!(
            seen.len() == 1 && seen[0].starts_with(".heft-partial-"),
            "{seen:?}"
        );
        progress.cancel();
        let copied = placed(copying.join().unwrap());
        assert!(copied.cancelled && copied.to.is_empty() && copied.problems.is_empty());
        assert!(progress.amount().files < FILES as u64);
        assert!(dir.names("into").is_empty());
        assert_eq!(dir.names("from").len(), FILES);
    }

    #[test]
    fn a_move_by_copying_removes_only_what_was_copied() {
        let dir = Fixture::new();
        dir.folder("from/inner");
        dir.folder("into");
        dir.file("from/inner/one", "one");
        fs::hard_link(dir.at("from/inner/one"), dir.at("from/two")).unwrap();
        symlink("inner", dir.at("from/link")).unwrap();
        let report = move_by_copying(&dir.target("from"), &dir.text("into"));
        let ActionReport::Placed(report) = report else {
            panic!()
        };
        assert!(matches!(
            report.placed()[0].source,
            PlacementSource::MovedByCopy(_)
        ));
        assert!(report.failures().is_empty());
        assert_eq!(dir.names(""), ["into"]);
        assert_eq!(dir.names("into/from"), ["inner", "link", "two"]);
        assert_eq!(dir.read("into/from/inner/one"), "one");

        dir.folder("again");
        let moved = copy_to_free_path(
            &dir.at("into/from"),
            &dir.at("again/from"),
            TransferMode::Move,
            &ActionProgress::new(),
        );
        dir.file("into/from/late", "written during the move");
        fs::remove_file(dir.at("into/from/link")).unwrap();
        dir.file("into/from/link", "replaced during the move");
        let left = moved.ok().unwrap().remove(&dir.at("again"));
        assert_eq!(left, Some(dir.at("into/from/link")));
        assert_eq!(dir.names("into/from"), ["late", "link"]);
        assert_eq!(dir.read("into/from/late"), "written during the move");
        assert_eq!(dir.names("again/from"), ["inner", "link", "two"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_move_to_another_disk_keeps_content_and_extended_attributes() {
        let memory = Path::new("/dev/shm");
        let dir = Fixture::new();
        let same = |folder: FileIdentity| folder.same_device(identity(&dir.root).unwrap());
        if identity(memory).is_none_or(same) {
            return;
        }
        let other = Fixture::inside(memory);
        dir.folder("from");
        dir.file("from/note", "note");
        let attribute = |path: &Path, value: Option<&[u8]>| {
            use std::os::fd::AsRawFd;
            let file = fs::File::open(path).unwrap();
            let name = c"user.heft";
            let mut buffer = [0_u8; 8];
            let size = match value {
                Some(value) => unsafe {
                    let size = value.len();
                    libc::fsetxattr(
                        file.as_raw_fd(),
                        name.as_ptr(),
                        value.as_ptr().cast(),
                        size,
                        0,
                    );
                    0
                },
                None => unsafe {
                    let size = buffer.len();
                    let into = buffer.as_mut_ptr().cast();
                    libc::fgetxattr(file.as_raw_fd(), name.as_ptr(), into, size)
                },
            };
            buffer[..usize::try_from(size).unwrap_or(0)].to_vec()
        };
        attribute(&dir.at("from/note"), Some(b"kept"));
        let before = attribute(&dir.at("from/note"), None);
        let progress = ActionProgress::new();
        let into = other.root.to_str().unwrap();
        let sent = placed(transfer(
            &[dir.target("from")],
            into,
            TransferMode::Move,
            &progress,
        ));
        assert_eq!(sent.to, [other.text("from")]);
        assert_eq!(progress.amount().total_bytes, 4);
        assert!(dir.names("").is_empty());
        assert_eq!(other.names(""), ["from"]);
        assert_eq!(other.read("from/note"), "note");
        assert_eq!(attribute(&other.at("from/note"), None), before);
    }
}

use crate::free_path::is_occupied;
use heft_core::action::{ActionProgress, PlacementProblem};
use std::path::{Path, PathBuf};
use std::{fs, io};

#[cfg(not(unix))]
mod other;
#[cfg(unix)]
mod unix;
#[cfg(not(unix))]
pub(crate) use other::copy_to_free_path;
#[cfg(unix)]
pub(crate) use unix::copy_to_free_path;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    Cancelled,
    Failed {
        path: PathBuf,
        problem: PlacementProblem,
    },
}

pub(crate) struct Unfinished {
    pub(crate) stop: Stop,
    pub(crate) partial: Option<PathBuf>,
}

impl Stop {
    pub(crate) fn at(path: &Path, problem: PlacementProblem) -> Self {
        Self::Failed {
            path: path.to_owned(),
            problem,
        }
    }
}

pub(crate) fn problem(error: &io::Error) -> PlacementProblem {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => PlacementProblem::Changed,
        _ if is_occupied(error) => PlacementProblem::Occupied,
        _ => PlacementProblem::System(error.to_string()),
    }
}

trait At<T> {
    fn at(self, path: &Path) -> Result<T, Stop>;
}

impl<T> At<T> for io::Result<T> {
    fn at(self, path: &Path) -> Result<T, Stop> {
        self.map_err(|error| Stop::at(path, problem(&error)))
    }
}

pub(crate) fn measure(source: &Path, progress: &ActionProgress) -> Result<(), Stop> {
    let mut pending = vec![source.to_owned()];
    while let Some(path) = pending.pop() {
        stop_if_cancelled(progress)?;
        let meta = fs::symlink_metadata(&path).at(&path)?;
        if meta.is_dir() {
            for entry in fs::read_dir(&path).at(&path)? {
                pending.push(entry.at(&path)?.path());
            }
        } else if meta.is_file() {
            progress.expect(1, meta.len());
        } else if !meta.is_symlink() {
            return Err(Stop::at(&path, PlacementProblem::SpecialFile));
        }
    }
    Ok(())
}

fn stop_if_cancelled(progress: &ActionProgress) -> Result<(), Stop> {
    if progress.is_cancelled() {
        Err(Stop::Cancelled)
    } else {
        Ok(())
    }
}

use super::{Stop, Unfinished};
use heft_core::action::{ActionProgress, PlacementProblem, TransferMode};
use std::io;
use std::path::{Path, PathBuf};

pub(crate) fn copy_to_free_path(
    source: &Path,
    _: &Path,
    _: TransferMode,
    _: &ActionProgress,
) -> Result<Originals, Unfinished> {
    let unsupported = io::Error::from(io::ErrorKind::Unsupported).to_string();
    Err(Unfinished {
        stop: Stop::at(source, PlacementProblem::System(unsupported)),
        partial: None,
    })
}

pub(crate) struct Originals;

impl Originals {
    pub(crate) fn remove(self, _: &Path) -> Option<PathBuf> {
        None
    }
}

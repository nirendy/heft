use crate::resources::ProcessInfo;
use crate::safety::Protection;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub type ActionOutcome = Result<ActionReport, ActionError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Remove {
        targets: Vec<FileTarget>,
        mode: RemovalMode,
    },
    Restore {
        items: Vec<TrashedItem>,
    },
    Signal {
        target: ProcessTarget,
        signal: ProcessSignal,
    },
    Rename {
        target: FileTarget,
        name: String,
    },
    CreateFolder {
        folder: String,
        name: String,
    },
    Transfer {
        targets: Vec<FileTarget>,
        folder: String,
        mode: TransferMode,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionReport {
    Removal {
        mode: RemovalMode,
        removed: Vec<String>,
        failures: Vec<PathFailure>,
        #[serde(default)]
        trashed: Vec<TrashedItem>,
    },
    Restored {
        restored: Vec<String>,
        failures: Vec<PathFailure>,
    },
    Signaled {
        target: ProcessTarget,
        signal: ProcessSignal,
    },
    Placed {
        change: PlacementChange,
        placed: Vec<Placement>,
        failures: Vec<PlacementFailure>,
        cancelled: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionError {
    EmptySelection,
    UnknownHome,
    BlockedPath { path: String, reason: Protection },
    BlockedProcess { pid: u32, reason: Protection },
    ProcessChanged { pid: u32 },
    ProcessUnavailable { pid: u32 },
    SignalFailed { pid: u32 },
    SystemUnavailable,
    AgentRequired,
    RemoteRemovalDisabled,
    Unconfirmed,
    InvalidName { name: String },
    NoFolder { path: String },
    AgentOutdated,
    HubReadOnly,
}

impl Action {
    pub fn check_remote(&self) -> Result<(), ActionError> {
        match self {
            Action::Remove { .. } | Action::Restore { .. } => {
                Err(ActionError::RemoteRemovalDisabled)
            }
            Action::Signal { .. }
            | Action::Rename { .. }
            | Action::CreateFolder { .. }
            | Action::Transfer { .. } => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTarget {
    pub path: String,
    pub identity: crate::tree::FileIdentity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferMode {
    Copy,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlacementChange {
    Renamed,
    FolderCreated,
    Copied,
    Moved,
}

impl From<TransferMode> for PlacementChange {
    fn from(mode: TransferMode) -> Self {
        match mode {
            TransferMode::Copy => Self::Copied,
            TransferMode::Move => Self::Moved,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub from: Option<String>,
    pub to: String,
    pub copied: bool,
    pub original_left: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlacementProblem {
    Occupied,
    AlreadyThere,
    Changed,
    Redirected,
    InsideItself,
    SpecialFile,
    OriginalLeft,
    PartialLeft,
    System(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlacementFailure {
    pub path: String,
    pub problem: PlacementProblem,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopiedAmount {
    pub files: u64,
    pub bytes: u64,
    pub total_files: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Default)]
pub struct ActionProgress {
    cancelled: AtomicBool,
    files: AtomicU64,
    bytes: AtomicU64,
    total_files: AtomicU64,
    total_bytes: AtomicU64,
}

impl ActionProgress {
    pub const fn new() -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            files: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            total_files: AtomicU64::new(0),
            total_bytes: AtomicU64::new(0),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn expect(&self, files: u64, bytes: u64) {
        self.total_files.fetch_add(files, Ordering::Relaxed);
        self.total_bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn add_file(&self) {
        self.files.fetch_add(1, Ordering::Relaxed);
    }

    pub fn add_bytes(&self, bytes: u64) {
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    pub fn amount(&self) -> CopiedAmount {
        CopiedAmount {
            files: self.files.load(Ordering::Relaxed),
            bytes: self.bytes.load(Ordering::Relaxed),
            total_files: self.total_files.load(Ordering::Relaxed),
            total_bytes: self.total_bytes.load(Ordering::Relaxed),
        }
    }

    pub fn report(&self, amount: CopiedAmount) {
        self.files.store(amount.files, Ordering::Relaxed);
        self.bytes.store(amount.bytes, Ordering::Relaxed);
        self.total_files
            .store(amount.total_files, Ordering::Relaxed);
        self.total_bytes
            .store(amount.total_bytes, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashedItem {
    pub path: String,
    pub trashed_as: String,
    pub identity: crate::tree::FileIdentity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemovalFailure {
    Changed,
    Occupied,
    System(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathFailure {
    pub path: String,
    pub diagnostic: RemovalFailure,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemovalMode {
    Trash,
    Permanent,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessSignal {
    Terminate,
    Kill,
}

impl ProcessSignal {
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Terminate => "SIGTERM",
            Self::Kill => "SIGKILL",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessTarget {
    pub pid: u32,
    pub name: String,
    pub start_time: NonZeroU64,
}

impl TryFrom<&ProcessInfo> for ProcessTarget {
    type Error = ActionError;

    fn try_from(process: &ProcessInfo) -> Result<Self, Self::Error> {
        let start_time = process
            .start_time
            .ok_or(ActionError::ProcessUnavailable { pid: process.pid })?;
        Ok(Self {
            pid: process.pid,
            name: process.name.clone(),
            start_time,
        })
    }
}

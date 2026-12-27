use crate::resources::ProcessInfo;
use crate::safety::Protection;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

pub type ActionOutcome = Result<ActionReport, ActionError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Remove {
        targets: Vec<RemovalTarget>,
        mode: RemovalMode,
    },
    Restore {
        items: Vec<TrashedItem>,
    },
    Signal {
        target: ProcessTarget,
        signal: ProcessSignal,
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
}

impl Action {
    pub fn check_remote(&self) -> Result<(), ActionError> {
        match self {
            Action::Remove { .. } | Action::Restore { .. } => {
                Err(ActionError::RemoteRemovalDisabled)
            }
            Action::Signal { .. } => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemovalTarget {
    pub path: String,
    pub identity: crate::tree::FileIdentity,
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
    Hangup,
    Interrupt,
    Quit,
    Illegal,
    Trap,
    Abort,
    Bus,
    FloatingPointException,
    User1,
    Segv,
    User2,
    Pipe,
    Alarm,
    Child,
    Continue,
    Stop,
    TSTP,
    TTIN,
    TTOU,
    Urgent,
    XCPU,
    XFSZ,
    VirtualAlarm,
    Profiling,
    Winch,
    IO,
    Sys,

    Terminate,
    Kill,
}

impl ProcessSignal {
    pub const OTHER: &[Self] = &[
        Self::Hangup,
        Self::Interrupt,
        Self::Quit,
        Self::Illegal,
        Self::Trap,
        Self::Abort,
        Self::Bus,
        Self::FloatingPointException,
        Self::User1,
        Self::Segv,
        Self::User2,
        Self::Pipe,
        Self::Alarm,
        Self::Child,
        Self::Continue,
        Self::Stop,
        Self::TSTP,
        Self::TTIN,
        Self::TTOU,
        Self::Urgent,
        Self::XCPU,
        Self::XFSZ,
        Self::VirtualAlarm,
        Self::Profiling,
        Self::Winch,
        Self::IO,
        Self::Sys,
    ];
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Hangup => "SIGHUP",
            Self::Interrupt => "SIGINT",
            Self::Quit => "SIGQUIT",
            Self::Illegal => "SIGILL",
            Self::Trap => "SIGTRAP",
            Self::Abort => "SIGABRT",
            Self::Bus => "SIGBUS",
            Self::FloatingPointException => "SIGFPE",
            Self::User1 => "SIGUSR1",
            Self::Segv => "SIGSEGV",
            Self::User2 => "SIGUSR2",
            Self::Pipe => "SIGPIPE",
            Self::Alarm => "SIGALRM",
            Self::Child => "SIGCHLD",
            Self::Continue => "SIGCONT",
            Self::Stop => "SIGSTOP",
            Self::TSTP => "SIGTSTP",
            Self::TTIN => "SIGTTIN",
            Self::TTOU => "SIGTTOU",
            Self::Urgent => "SIGURG",
            Self::XCPU => "SIGXCPU",
            Self::XFSZ => "SIGXFSZ",
            Self::VirtualAlarm => "SIGVTALRM",
            Self::Profiling => "SIGPROF",
            Self::Winch => "SIGWINCH",
            Self::IO => "SIGIO",
            Self::Sys => "SIGSYS",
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

use crate::tr;
use heft_core::action::{
    ActionError, ActionOutcome, ActionReport, PathFailure, PlacementChange, PlacementFailure,
    PlacementProblem, RemovalFailure, RemovalMode,
};
use heft_core::safety::{Caution, Protection, SafetyVerdict};

pub fn outcome(result: &ActionOutcome) -> String {
    match result {
        Ok(ActionReport::Signaled { target, signal }) => format!(
            tr!(action_signal_sent),
            signal = signal.symbol(),
            name = target.name,
            pid = target.pid
        ),
        Ok(ActionReport::Removal {
            mode,
            removed,
            failures,
            ..
        }) => with_failures(removal_summary(*mode, removed.len()), failures),
        Ok(ActionReport::Restored { restored, failures }) => {
            let summary = match restored.len() {
                1 => tr!(action_restored_one).to_owned(),
                count => format!(tr!(action_restored_many), count = count),
            };
            with_failures(summary, failures)
        }
        Ok(ActionReport::Placed {
            change,
            placed,
            failures,
            cancelled,
        }) => {
            let summary = placement_summary(*change, placed.len());
            let summary = if *cancelled {
                format!(tr!(action_cancelled), summary = summary)
            } else {
                summary
            };
            match failures.first() {
                None => summary,
                Some(PlacementFailure { path, problem }) => {
                    incomplete(summary, failures.len(), path, placement_problem(problem))
                }
            }
        }
        Err(error) => failure(error),
    }
}

fn placement_summary(change: PlacementChange, count: usize) -> String {
    match (change, count) {
        (PlacementChange::Renamed, 0) => tr!(action_renamed_none).into(),
        (PlacementChange::Renamed, _) => tr!(action_renamed).into(),
        (PlacementChange::FolderCreated, 0) => tr!(action_folder_none).into(),
        (PlacementChange::FolderCreated, _) => tr!(action_folder_created).into(),
        (PlacementChange::Copied, 1) => tr!(action_copied_one).into(),
        (PlacementChange::Copied, _) => format!(tr!(action_copied_many), count = count),
        (PlacementChange::Moved, 1) => tr!(action_moved_one).into(),
        (PlacementChange::Moved, _) => format!(tr!(action_moved_many), count = count),
    }
}

fn placement_problem(problem: &PlacementProblem) -> &str {
    match problem {
        PlacementProblem::Occupied => tr!(action_path_occupied),
        PlacementProblem::AlreadyThere => tr!(destination_same),
        PlacementProblem::Changed => tr!(action_target_changed),
        PlacementProblem::Redirected => tr!(placement_redirected),
        PlacementProblem::InsideItself => tr!(placement_inside_itself),
        PlacementProblem::SpecialFile => tr!(placement_special_file),
        PlacementProblem::OriginalLeft => tr!(placement_original_left),
        PlacementProblem::PartialLeft => tr!(placement_partial_left),
        PlacementProblem::System(message) => message,
    }
}

fn with_failures(summary: String, failures: &[PathFailure]) -> String {
    let Some(failed) = failures.first() else {
        return summary;
    };
    let diagnostic = match &failed.diagnostic {
        RemovalFailure::Changed => tr!(action_target_changed),
        RemovalFailure::Occupied => tr!(action_path_occupied),
        RemovalFailure::System(message) => message,
    };
    incomplete(summary, failures.len(), &failed.path, diagnostic)
}

fn incomplete(summary: String, count: usize, path: &str, diagnostic: &str) -> String {
    format!(
        tr!(action_incomplete),
        summary = summary,
        count = count,
        path = path,
        diagnostic = diagnostic
    )
}

pub fn safety(verdict: &SafetyVerdict) -> Option<&'static str> {
    match verdict {
        SafetyVerdict::Safe => None,
        SafetyVerdict::Protected(reason) => Some(protection(*reason)),
        SafetyVerdict::Caution(reason) => Some(match reason {
            Caution::SharedSoftware => tr!(safety_shared_software),
            Caution::NotRegenerable => tr!(safety_not_regenerable),
            Caution::PrivilegedProcess => tr!(safety_privileged_process),
        }),
    }
}

fn failure(error: &ActionError) -> String {
    match error {
        ActionError::EmptySelection => tr!(action_empty).into(),
        ActionError::UnknownHome => tr!(action_unknown_home).into(),
        ActionError::BlockedPath { path, reason } => format!(
            tr!(action_path_blocked),
            path = path,
            reason = protection(*reason)
        ),
        ActionError::BlockedProcess { pid, reason } => format!(
            tr!(action_process_blocked),
            pid = pid,
            reason = protection(*reason)
        ),
        ActionError::ProcessChanged { pid } => format!(tr!(action_process_changed), pid = pid),
        ActionError::ProcessUnavailable { pid } => {
            format!(tr!(action_process_unavailable), pid = pid)
        }
        ActionError::SignalFailed { pid } => format!(tr!(action_signal_failed), pid = pid),
        ActionError::SystemUnavailable => tr!(action_system_unavailable).into(),
        ActionError::AgentRequired => tr!(action_agent_required).into(),
        ActionError::RemoteRemovalDisabled => tr!(action_remote_removal_disabled).into(),
        ActionError::Unconfirmed => tr!(action_unconfirmed).into(),
        ActionError::InvalidName { name } => format!(tr!(action_invalid_name), name = name),
        ActionError::NoFolder { path } => format!(tr!(action_no_folder), path = path),
        ActionError::AgentOutdated => tr!(action_agent_outdated).into(),
        ActionError::HubReadOnly => tr!(action_hub_read_only).into(),
    }
}

fn removal_summary(mode: RemovalMode, count: usize) -> String {
    match (mode, count) {
        (RemovalMode::Trash, 1) => tr!(action_trashed_one).into(),
        (RemovalMode::Trash, _) => format!(tr!(action_trashed_many), count = count),
        (RemovalMode::Permanent, 1) => tr!(action_deleted_one).into(),
        (RemovalMode::Permanent, _) => format!(tr!(action_deleted_many), count = count),
    }
}

fn protection(reason: Protection) -> &'static str {
    match reason {
        Protection::AmbiguousPath => tr!(safety_ambiguous_path),
        Protection::SystemRoot => tr!(safety_system_root),
        Protection::SystemPath => tr!(safety_system_path),
        Protection::HomeDirectory => tr!(safety_home_directory),
        Protection::SharedFolder => tr!(safety_shared_folder),
        Protection::MountPoint => tr!(safety_mount_point),
        Protection::RootProcess => tr!(safety_root_process),
        Protection::SystemProcess => tr!(safety_system_process),
    }
}

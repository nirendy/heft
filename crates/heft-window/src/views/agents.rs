use egui::Color32;
use heft_remote::{AgentProblem, AgentStatus, AgentTask};
use heft_ui::{PillStyle, Theme, tr};

pub fn agent_problem(problem: &AgentProblem) -> &str {
    match problem {
        AgentProblem::FolderNotWritable => tr!(agent_folder_not_writable),
        AgentProblem::DiskFull => tr!(agent_disk_full),
        AgentProblem::HeftWasUpdated => tr!(agent_heft_was_updated),
        AgentProblem::Other(error) => error,
    }
}

pub fn agent_note(status: &AgentStatus) -> Option<&str> {
    match status {
        AgentStatus::Outdated(Some(problem)) | AgentStatus::Missing(Some(problem)) => {
            Some(agent_problem(problem))
        }
        AgentStatus::Unreachable(error) => Some(error),
        _ => None,
    }
}

pub fn agent_state<'a>(status: &'a AgentStatus, theme: &Theme) -> (&'a str, Color32) {
    match status {
        AgentStatus::Unknown => (tr!(agent_not_checked), theme.text_faint),
        AgentStatus::Installing(step) => (step, theme.accent),
        AgentStatus::Ready(_) => (tr!(agent_up_to_date), theme.ok),
        AgentStatus::Outdated(_) => (tr!(old_agent), theme.warn),
        AgentStatus::Missing(_) => (tr!(agent_missing), theme.text_dim),
        AgentStatus::Unreachable(_) => (tr!(cannot_connect), theme.warn),
    }
}

pub fn agent_button(
    status: &AgentStatus,
    updates_by_itself: bool,
) -> Option<(&'static str, PillStyle, AgentTask)> {
    match status {
        AgentStatus::Installing(_) => None,
        AgentStatus::Outdated(_) => {
            Some((tr!(update_agent), PillStyle::Primary, AgentTask::Update))
        }
        AgentStatus::Missing(_) => {
            Some((tr!(install_agent), PillStyle::Subtle, AgentTask::Install))
        }
        AgentStatus::Unknown | AgentStatus::Ready(_) | AgentStatus::Unreachable(_) => {
            let task = if updates_by_itself {
                AgentTask::Update
            } else {
                AgentTask::Check
            };
            Some((tr!(check_agent), PillStyle::Subtle, task))
        }
    }
}

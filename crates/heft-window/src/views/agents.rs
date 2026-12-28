use heft_remote::AgentProblem;
use heft_ui::tr;

pub fn agent_problem(problem: &AgentProblem) -> &str {
    match problem {
        AgentProblem::FolderNotWritable => tr!(agent_folder_not_writable),
        AgentProblem::DiskFull => tr!(agent_disk_full),
        AgentProblem::HeftWasUpdated => tr!(agent_heft_was_updated),
        AgentProblem::Other(error) => error,
    }
}

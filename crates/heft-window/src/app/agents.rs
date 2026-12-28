use super::HeftApp;
use crate::views::agents::agent_problem;
use heft_application::WorkerCommand;
use heft_core::HostId;
use heft_remote::{AgentStatus, AgentTask};
use heft_ui::tr;

impl HeftApp {
    pub(super) fn run_agent_task(&mut self, host_id: &HostId, task: AgentTask) {
        let Some(host) = self.hosts.get_mut(host_id) else {
            return;
        };
        if !host.profile.is_remote() || matches!(host.agent_status, AgentStatus::Installing(_)) {
            return;
        }
        host.agent_status = AgentStatus::Installing(tr!(connecting).into());
        let _ = self.worker.tx.send(WorkerCommand::EnsureAgent {
            host_id: host_id.clone(),
            task,
        });
    }

    pub(super) fn ensure_remote_agent_if_needed(&mut self, host_id: &HostId) {
        let host = self.hosts.get(host_id);
        if host.is_some_and(|host| {
            matches!(
                host.agent_status,
                AgentStatus::Unknown | AgentStatus::Unreachable(_)
            )
        }) {
            let task = if self.settings.auto_provision_remote_agent {
                AgentTask::Install
            } else {
                AgentTask::Check
            };
            self.run_agent_task(host_id, task);
        }
    }

    pub(super) fn recheck_returned_host(&mut self, host_id: &HostId) {
        let host = self.hosts.get(host_id);
        if host.is_some_and(|host| matches!(host.agent_status, AgentStatus::Unreachable(_))) {
            self.ensure_remote_agent_if_needed(host_id);
        }
    }

    pub(super) fn update_all_agents(&mut self) {
        self.update_quietly(self.hosts_order.clone());
    }

    pub(super) fn update_known_agents(&mut self) {
        if self.settings.auto_provision_remote_agent {
            let known = self.hosts_order.iter();
            let known = known.filter(|id| self.settings.agent_hosts.contains(id));
            self.update_quietly(known.cloned().collect());
        }
    }

    fn update_quietly(&mut self, host_ids: Vec<HostId>) {
        for host_id in host_ids {
            self.run_agent_task(&host_id, AgentTask::Update);
            self.quiet_agents.insert(host_id);
        }
    }

    pub(super) fn receive_agent_status(&mut self, host_id: &HostId, status: AgentStatus) {
        let Some(host) = self.hosts.get_mut(host_id) else {
            return;
        };
        host.agent_status = status.clone();
        if matches!(status, AgentStatus::Installing(_)) {
            return;
        }
        let label = host.profile.label.clone();
        let is_watched = !host.telemetry_history.is_empty() || host.last_error.is_some();
        if is_watched {
            self.request_telemetry(host_id, self.poll_detail(host_id));
        }
        self.remember_agent(host_id, &status);
        if self.quiet_agents.remove(host_id) {
            return;
        }
        let message = match &status {
            AgentStatus::Outdated(Some(problem)) => {
                let reason = agent_problem(problem);
                format!(tr!(old_agent_fmt), host = label, reason = reason)
            }
            AgentStatus::Missing(Some(problem)) => {
                let reason = agent_problem(problem);
                format!(tr!(no_agent_fmt), host = label, reason = reason)
            }
            AgentStatus::Unreachable(error) => {
                format!(tr!(unreachable_fmt), host = label, reason = error)
            }
            _ => return,
        };
        self.push_toast(message, true);
    }

    fn remember_agent(&mut self, host_id: &HostId, status: &AgentStatus) {
        let known = &mut self.settings.agent_hosts;
        let changed = match status {
            AgentStatus::Ready(_) | AgentStatus::Outdated(_) => known.insert(host_id.clone()),
            AgentStatus::Missing(_) => known.remove(host_id),
            _ => false,
        };
        if changed {
            self.persist_settings();
        }
    }
}

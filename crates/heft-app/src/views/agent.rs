use egui::Ui;
use heft_remote::{AgentOperation, AgentPhase, AgentStatus};
use heft_ui::{Theme, badge, tr, with_alpha};

pub(super) fn controls(ui: &mut Ui, status: &AgentStatus, theme: &Theme) -> Option<AgentOperation> {
    let expected = env!("CARGO_PKG_VERSION");
    let (label, color) = match status {
        AgentStatus::Ready(v) => (format!(tr!(agent_current_fmt), v), theme.ok),
        AgentStatus::Missing => (tr!(agent_missing).into(), theme.warn),
        AgentStatus::Outdated(v) => (format!(tr!(agent_update_fmt), v, expected), theme.warn),
        AgentStatus::Newer(v) => (format!(tr!(agent_newer_fmt), v), theme.warn),
        AgentStatus::Installing(phase) => {
            let text = match phase {
                AgentPhase::Checking => tr!(checking_remote_host),
                AgentPhase::Uploading => tr!(agent_uploading),
                AgentPhase::Building => tr!(agent_building),
            };
            (text.into(), theme.accent)
        }
        AgentStatus::Fallback(_) => (tr!(agent_failed).into(), theme.warn),
        AgentStatus::Unknown => (tr!(agent_unchecked).into(), theme.text_dim),
    };
    badge(ui, &label, with_alpha(color, 0.16), color);
    if matches!(status, AgentStatus::Installing(_)) {
        ui.spinner();
        return None;
    }
    let install = match status {
        AgentStatus::Missing => Some(tr!(install_agent)),
        AgentStatus::Outdated(_) => Some(tr!(update_agent)),
        _ => None,
    };
    if let Some(text) = install
        && ui.button(text).clicked()
    {
        return Some(AgentOperation::Install);
    }
    if let AgentStatus::Fallback(reason) = status {
        ui.label(tr!(agent_details)).on_hover_text(reason);
    }
    ui.small_button(tr!(verify_agent))
        .clicked()
        .then_some(AgentOperation::Check)
}

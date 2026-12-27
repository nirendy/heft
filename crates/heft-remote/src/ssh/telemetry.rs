use super::*;

impl SshEndpoint {
    pub(crate) fn poll_telemetry(
        &self,
        session: &AgentSession,
        detail: TelemetryDetail,
    ) -> Result<(TelemetrySnapshot, bool)> {
        if let Some(evt) = session.ask(AgentRequest::Telemetry { detail })? {
            match evt {
                AgentEvent::Telemetry { mut snapshot } => {
                    if detail == TelemetryDetail::Summary {
                        snapshot.processes.clear();
                    }
                    let cores = &snapshot.cpu.per_core_pct;
                    if !cores.is_empty() && cores.len() == snapshot.host.core_count {
                        snapshot.cpu.total_pct = cores.iter().sum::<f32>() / cores.len() as f32;
                    }
                    snapshot.host.id.clone_from(&self.id);
                    snapshot.host.label.clone_from(&self.label);
                    snapshot.host.is_remote = true;
                    return Ok((*snapshot, true));
                }
                AgentEvent::Error { message } => bail!("{message}"),
                _ => bail!("Expected telemetry response"),
            }
        }
        let snap = self.telemetry_posix_fallback(detail)?;
        Ok((snap, false))
    }
}

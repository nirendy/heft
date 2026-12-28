use super::*;
use crate::machine::Machine;

impl SshEndpoint {
    pub(crate) fn poll_telemetry(
        &self,
        machine: &Machine,
        detail: TelemetryDetail,
    ) -> Result<(TelemetrySnapshot, bool)> {
        let open = || AgentSession::start(self);
        if let Some(mut snapshot) = machine.read(&self.id, detail, open)? {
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
            return Ok((snapshot, true));
        }
        let snap = self.telemetry_posix_fallback(detail)?;
        Ok((snap, false))
    }
}

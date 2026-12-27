use crate::provision::{AgentUse, select_agent};
use anyhow::{Context, Result, bail, ensure};
use chrono::Utc;
use heft_core::HostId;
use heft_core::dupes::DuplicateReport;
use heft_core::protocol::{AgentEvent, AgentRequest};
use heft_core::resources::{
    CpuSnapshot, DiskVolumeInfo, HostInfo, MemorySnapshot, ProcessInfo, TelemetrySnapshot,
};

use heft_core::action::{Action, ActionError, ActionOutcome};
use heft_core::tree::DiskTree;
use heft_scanner::{ScanOptions, ScanProgress};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;

mod du;
mod session;

#[derive(Debug, Clone)]
pub struct SshEndpoint {
    pub id: HostId,
    pub label: String,
    pub target: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<PathBuf>,
}

impl SshEndpoint {
    pub(crate) fn base_ssh_command(&self) -> Command {
        let mut cmd = Command::new("ssh");
        cmd.args([
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=10",
            "-o",
            "ServerAliveCountMax=2",
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=accept-new",
        ]);
        #[cfg(unix)]
        cmd.args([
            "-o",
            "ControlMaster=auto",
            "-o",
            "ControlPath=/tmp/heft-ssh-%C",
            "-o",
            "ControlPersist=300",
        ]);
        if let Some(port) = self.port {
            cmd.args(["-p", &port.to_string()]);
        }
        if let Some(id_file) = &self.identity_file {
            cmd.arg("-i").arg(id_file);
        }
        cmd.arg("--");
        if let Some(user) = &self.user {
            cmd.arg(format!("{user}@{}", self.target));
        } else {
            cmd.arg(&self.target);
        }
        cmd
    }

    pub(super) fn scan_disk(
        &self,
        path: &str,
        options: &ScanOptions,
        progress: &ScanProgress,
        on_progress: &mut dyn FnMut(u64, u64, &str),
        on_partial: &dyn Fn(DiskTree),
    ) -> Result<(DiskTree, bool)> {
        let req = AgentRequest::ScanDisk {
            path: path.to_owned(),
            max_depth: options.max_depth,
            include_hidden: options.include_hidden,
        };
        let event = self.try_agent_rpc(&req, &progress.cancel, |event| {
            if let AgentEvent::ScanProgress {
                files,
                bytes,
                current_path,
                preview,
            } = event
            {
                on_progress(files, bytes, &current_path);
                if let Some(preview) = preview {
                    on_partial(preview.into_tree());
                }
            }
        })?;
        match event {
            Some(AgentEvent::ScanComplete { tree, .. }) => Ok((tree, true)),
            Some(AgentEvent::Error { message }) => bail!("{message}"),
            Some(_) => bail!(std::io::Error::from(std::io::ErrorKind::InvalidData)),
            None => {
                let tree = du::scan(self, path, options, progress, on_progress, on_partial)?;
                Ok((tree, false))
            }
        }
    }

    fn try_agent_rpc(
        &self,
        req: &AgentRequest,
        cancel: &AtomicBool,
        on_progress: impl FnMut(AgentEvent),
    ) -> Result<Option<AgentEvent>> {
        let lookup = select_agent(match req {
            AgentRequest::Execute { .. } => AgentUse::Modify,
            AgentRequest::Hello
            | AgentRequest::ScanDisk { .. }
            | AgentRequest::Telemetry
            | AgentRequest::FindDupes { .. } => AgentUse::Inspect,
        });
        let mut command = self.base_ssh_command();
        let preview = heft_core::scan_preview::ScanPreview::ENV;
        command.arg(format!(
            r#"{lookup}
[ -n "$agent" ] || exit 127
export {preview}=1
exec "$agent" --agent --stdio"#
        ));
        agent_reply(command, &serde_json::to_vec(req)?, cancel, on_progress)
    }

    pub fn poll_telemetry(&self) -> Result<(TelemetrySnapshot, bool)> {
        if let Some(evt) =
            self.try_agent_rpc(&AgentRequest::Telemetry, &AtomicBool::new(false), |_| {})?
        {
            match evt {
                AgentEvent::Telemetry { mut snapshot } => {
                    snapshot.host.id.clone_from(&self.id);
                    snapshot.host.label.clone_from(&self.label);
                    snapshot.host.is_remote = true;
                    return Ok((snapshot, true));
                }
                AgentEvent::Error { message } => bail!("{message}"),
                _ => {}
            }
        }
        let snap = self.telemetry_posix_fallback()?;
        Ok((snap, false))
    }

    fn telemetry_posix_fallback(&self) -> Result<TelemetrySnapshot> {
        const PROBE: &str = r#"
printf '===SYS===\n'
uname -s
uname -m
hostname
if [ "$(uname -s)" = "Darwin" ]; then
  sysctl -n machdep.cpu.brand_string 2>/dev/null || echo "Apple Silicon"
  sysctl -n hw.ncpu 2>/dev/null || echo 1
  sysctl -n hw.memsize 2>/dev/null || echo 0
  sysctl -n vm.loadavg 2>/dev/null || echo "0 0 0"
  top -l 1 -n 0 2>/dev/null | grep "CPU usage" | head -n 1 || true
  vm_stat 2>/dev/null || true
else
  grep -m1 "model name" /proc/cpuinfo 2>/dev/null | cut -d: -f2- || echo "Linux CPU"
  nproc 2>/dev/null || echo 1
  grep MemTotal /proc/meminfo 2>/dev/null || echo "MemTotal: 0 kB"
  cat /proc/loadavg 2>/dev/null || echo "0 0 0"
  grep -E "MemTotal|MemAvailable|SwapTotal|SwapFree" /proc/meminfo 2>/dev/null || true
  head -n 1 /proc/stat 2>/dev/null || true
fi
printf '===DF===\n'
df -Pk 2>/dev/null || true
printf '===PS===\n'
ps -axo pid=,ppid=,pcpu=,rss=,user=,comm= 2>/dev/null | head -n 150 || true
"#;
        let mut cmd = self.base_ssh_command();
        cmd.arg(PROBE);
        let output = cmd
            .output()
            .context("Failed to execute ssh telemetry probe")?;
        if !output.status.success() || !output.stdout.starts_with(b"===SYS===\n") {
            let err = String::from_utf8_lossy(&output.stderr);
            bail!("SSH telemetry probe failed: {}", err.trim());
        }
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(parse_posix_telemetry(&self.id, &self.label, &text))
    }

    pub fn find_dupes(&self, path: &str, min_size: u64) -> Result<DuplicateReport> {
        let req = AgentRequest::FindDupes {
            path: path.to_string(),
            min_size,
        };
        if let Some(evt) = self.try_agent_rpc(&req, &AtomicBool::new(false), |_| {})? {
            match evt {
                AgentEvent::DupeComplete { report } => return Ok(report),
                AgentEvent::Error { message } => bail!("{message}"),
                _ => {}
            }
        }
        bail!(
            "Remote duplicate scanning requires `heft-agent` installed on '{}' (~/.local/bin/heft-agent)",
            self.target
        )
    }

    pub(crate) fn execute(&self, action: Action) -> ActionOutcome {
        let request = AgentRequest::Execute { action };
        match self.try_agent_rpc(&request, &AtomicBool::new(false), |_| {}) {
            Ok(Some(AgentEvent::ActionResult { outcome })) => outcome,
            Ok(None) => Err(ActionError::AgentRequired),
            _ => Err(ActionError::Unconfirmed),
        }
    }
}

fn agent_reply(
    command: Command,
    input: &[u8],
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(AgentEvent),
) -> Result<Option<AgentEvent>> {
    let mut terminal = None;
    let mut started = false;
    let status = session::run(command, input, cancel, 128 * 1024 * 1024, |line| {
        if line.iter().all(u8::is_ascii_whitespace) {
            return Ok(());
        }
        ensure!(
            terminal.is_none(),
            std::io::Error::from(std::io::ErrorKind::InvalidData)
        );
        started = true;
        match serde_json::from_slice(line)? {
            event @ AgentEvent::ScanProgress { .. } => on_progress(event),
            event => terminal = Some(event),
        }
        Ok(())
    })?;
    match status {
        session::Exit::MissingAgent if !started => Ok(None),
        session::Exit::Success if terminal.is_some() => Ok(terminal),
        _ => bail!(std::io::Error::from(std::io::ErrorKind::UnexpectedEof)),
    }
}

fn parse_posix_telemetry(host_id: &HostId, label: &str, text: &str) -> TelemetrySnapshot {
    let mut section = "";
    let mut sys_lines = Vec::new();
    let mut df_lines = Vec::new();
    let mut ps_lines = Vec::new();

    for line in text.lines() {
        match line.trim() {
            "===SYS===" => section = "SYS",
            "===DF===" => section = "DF",
            "===PS===" => section = "PS",
            _ => match section {
                "SYS" => sys_lines.push(line),
                "DF" => df_lines.push(line),
                "PS" => ps_lines.push(line),
                _ => {}
            },
        }
    }

    let os = sys_lines
        .first()
        .copied()
        .unwrap_or("Unix")
        .trim()
        .to_string();
    let arch = sys_lines
        .get(1)
        .copied()
        .unwrap_or("unknown")
        .trim()
        .to_string();
    let hostname = sys_lines
        .get(2)
        .copied()
        .unwrap_or(label)
        .trim()
        .to_string();
    let cpu_brand = sys_lines
        .get(3)
        .copied()
        .unwrap_or("CPU")
        .trim()
        .to_string();
    let core_count = sys_lines
        .get(4)
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(1);

    let mut total_memory = 0u64;
    let mut available_bytes = 0u64;
    let mut total_cpu_pct = 0.0f32;
    let mut load_avg = [0.0f64; 3];

    for line in &sys_lines {
        let trimmed = line.trim();
        if let Ok(bytes) = trimmed.parse::<u64>()
            && bytes > 1024 * 1024
            && total_memory == 0
        {
            total_memory = bytes;
        }
        if let Some(rest) = trimmed.strip_prefix("MemTotal:") {
            if let Some(kb) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
            {
                total_memory = kb.saturating_mul(1024);
            }
        } else if let Some(rest) = trimmed.strip_prefix("MemAvailable:") {
            if let Some(kb) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
            {
                available_bytes = kb.saturating_mul(1024);
            }
        } else if trimmed.starts_with("CPU usage:") {
            if let Some(idle_part) = trimmed.split(',').find(|p| p.contains("idle"))
                && let Some(pct_str) = idle_part.trim().split('%').next()
                && let Ok(idle) = pct_str.trim().parse::<f32>()
            {
                total_cpu_pct = (100.0 - idle).clamp(0.0, 100.0);
            }
        } else if trimmed.starts_with('{') || trimmed.split_whitespace().count() >= 3 {
            let clean = trimmed.trim_matches(|c| c == '{' || c == '}');
            let nums: Vec<f64> = clean
                .split_whitespace()
                .take(3)
                .filter_map(|s| s.parse::<f64>().ok())
                .collect();
            if nums.len() == 3 && load_avg == [0.0, 0.0, 0.0] {
                load_avg = [nums[0], nums[1], nums[2]];
            }
        }
    }

    let mut volumes = Vec::new();
    for line in df_lines.iter().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 6
            && let (Ok(total_k), Ok(used_k), Ok(avail_k)) = (
                cols[1].parse::<u64>(),
                cols[2].parse::<u64>(),
                cols[3].parse::<u64>(),
            )
            && total_k > 0
        {
            volumes.push(DiskVolumeInfo {
                name: cols[0].to_string(),
                mount_point: cols[5].to_string(),
                fs_type: "remote".to_string(),
                total_bytes: total_k.saturating_mul(1024),
                used_bytes: used_k.saturating_mul(1024),
                available_bytes: avail_k.saturating_mul(1024),
            });
        }
    }

    let mut processes = Vec::new();
    for line in &ps_lines {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 6
            && let (Ok(pid), Ok(ppid), Ok(cpu), Ok(rss_kb)) = (
                cols[0].parse::<u32>(),
                cols[1].parse::<u32>(),
                cols[2].parse::<f32>(),
                cols[3].parse::<u64>(),
            )
        {
            let user = cols[4].to_string();
            let comm = cols[5..].join(" ");
            let name = comm.rsplit('/').next().unwrap_or(&comm).to_string();
            processes.push(ProcessInfo {
                start_time: None,
                pid,
                ppid: Some(ppid),
                name,
                exe: if comm.starts_with('/') {
                    Some(comm)
                } else {
                    None
                },
                cwd: None,
                cpu_pct: cpu,
                rss_bytes: rss_kb.saturating_mul(1024),
                footprint_bytes: None,
                status: "Run".to_string(),
                user: Some(user),
            });
        }
    }
    if total_cpu_pct == 0.0 && core_count > 0 {
        let sum_cpu: f32 = processes.iter().map(|p| p.cpu_pct).sum();
        total_cpu_pct = (sum_cpu / core_count as f32).clamp(0.0, 100.0);
    }

    let used_bytes = total_memory.saturating_sub(available_bytes);

    TelemetrySnapshot {
        timestamp_ms: Utc::now().timestamp_millis(),
        host: HostInfo {
            id: host_id.clone(),
            label: label.to_string(),
            hostname,
            os,
            arch,
            cpu_brand,
            core_count,
            total_memory,
            boot_id: None,
            is_remote: true,
        },
        cpu: CpuSnapshot {
            total_pct: total_cpu_pct,
            per_core_pct: vec![total_cpu_pct; core_count.max(1)],
            load_avg,
        },
        memory: MemorySnapshot {
            total_bytes: total_memory,
            used_bytes,
            available_bytes,
            swap_total: 0,
            swap_used: 0,
            pressure: None,
        },
        volumes,
        processes,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use heft_core::scan_preview::ScanPreview;
    use std::sync::atomic::Ordering;

    #[test]
    fn progress_is_inspectable_but_never_a_completed_scan() -> Result<()> {
        let old = r#"{"type":"ScanProgress","files":0,"bytes":0,"current_path":"/demo"}"#;
        let preview = AgentEvent::ScanProgress {
            files: 1,
            bytes: 42,
            current_path: "/demo".into(),
            preview: Some(ScanPreview::from_tree(&DiskTree::new("/demo"))),
        };
        let input = format!("{old}\n{}", serde_json::to_string(&preview)?);
        let mut observed = Vec::new();
        let cancel = AtomicBool::new(false);
        let incomplete = agent_reply(Command::new("cat"), input.as_bytes(), &cancel, |event| {
            if let AgentEvent::ScanProgress { preview, .. } = event {
                observed.push(preview.map(|p| p.into_tree().root_path));
            }
        });
        assert_eq!(observed, [None, Some("/demo".into())]);
        assert!(incomplete.is_err());
        let mut process = Command::new("sh");
        process.args(["-c", "cat; exit 255"]);
        let complete = serde_json::to_vec(&AgentEvent::ScanComplete {
            tree: DiskTree::new("/demo"),
            elapsed_ms: 1,
        })?;
        assert!(agent_reply(process, &complete, &cancel, |_| {}).is_err());
        let cancelled = agent_reply(Command::new("cat"), input.as_bytes(), &cancel, |_| {
            cancel.store(true, Ordering::Relaxed);
        });
        assert_eq!(
            cancelled.unwrap_err().downcast::<std::io::Error>()?.kind(),
            std::io::ErrorKind::Interrupted
        );
        Ok(())
    }
}

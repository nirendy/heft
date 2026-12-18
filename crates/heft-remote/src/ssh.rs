use crate::hosts::HostKind;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use heft_core::dupes::DuplicateReport;
use heft_core::protocol::{AgentEvent, AgentRequest};
use heft_core::resources::{
    CpuSnapshot, DiskVolumeInfo, HostInfo, MemorySnapshot, ProcessInfo, TelemetrySnapshot,
};
use heft_core::safety::{SafetyVerdict, evaluate_path_safety, evaluate_process_safety};
use heft_core::tree::{DiskTree, NodeId, NodeKind};
use heft_scanner::actions::ActionOutcome;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct SshEndpoint {
    pub id: String,
    pub label: String,
    pub target: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<PathBuf>,
}

impl SshEndpoint {
    pub fn from_host(id: &str, label: &str, kind: &HostKind) -> Option<Self> {
        match kind {
            HostKind::Local => None,
            HostKind::Ssh {
                target,
                user,
                port,
                identity_file,
                ..
            } => Some(Self {
                id: id.to_string(),
                label: label.to_string(),
                target: target.clone(),
                user: user.clone(),
                port: *port,
                identity_file: identity_file.clone(),
            }),
        }
    }

    pub(crate) fn base_ssh_command(&self) -> Command {
        let mut cmd = Command::new("ssh");
        cmd.args([
            "-o",
            "ConnectTimeout=10",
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
        if let Some(user) = &self.user {
            cmd.arg(format!("{user}@{}", self.target));
        } else {
            cmd.arg(&self.target);
        }
        cmd
    }

    pub fn try_agent_rpc<F>(
        &self,
        req: &AgentRequest,
        mut on_event: F,
    ) -> Result<Option<AgentEvent>>
    where
        F: FnMut(&AgentEvent),
    {
        let ver = env!("CARGO_PKG_VERSION");
        let remote_launch = format!(
            r#"if [ -x "$HOME/.cache/heft/heft-agent-{ver}" ]; then exec "$HOME/.cache/heft/heft-agent-{ver}" --agent --stdio; elif command -v heft-agent >/dev/null 2>&1; then exec heft-agent --agent --stdio; elif [ -x "$HOME/.local/bin/heft-agent" ]; then exec "$HOME/.local/bin/heft-agent" --agent --stdio; elif [ -x "$HOME/.cargo/bin/heft-agent" ]; then exec "$HOME/.cargo/bin/heft-agent" --agent --stdio; else exit 127; fi"#
        );

        let mut cmd = self.base_ssh_command();
        cmd.arg(&remote_launch)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().context("Failed to launch ssh")?;
        {
            let mut stdin = child.stdin.take().context("Missing ssh stdin")?;
            let line = serde_json::to_string(req)?;
            writeln!(stdin, "{line}")?;
            stdin.flush()?;
        }

        let stdout = child.stdout.take().context("Missing ssh stdout")?;
        let reader = BufReader::new(stdout);
        let mut final_event: Option<AgentEvent> = None;

        for line in reader.lines() {
            let line = line?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(evt) = serde_json::from_str::<AgentEvent>(trimmed) {
                on_event(&evt);
                match &evt {
                    AgentEvent::ScanProgress { .. } => {}
                    _ => {
                        final_event = Some(evt);
                        break;
                    }
                }
            }
        }

        let status = child.wait()?;
        if status.code() == Some(127) && final_event.is_none() {
            return Ok(None);
        }
        if !status.success() && final_event.is_none() {
            let mut err_text = String::new();
            if let Some(mut stderr) = child.stderr {
                use std::io::Read;
                let _ = stderr.read_to_string(&mut err_text);
            }
            bail!("SSH command failed ({}): {}", status, err_text.trim());
        }

        Ok(final_event)
    }

    pub fn scan_disk<F>(
        &self,
        path: &str,
        max_depth: usize,
        mut on_progress: F,
    ) -> Result<(DiskTree, bool)>
    where
        F: FnMut(u64, u64, &str),
    {
        let req = AgentRequest::ScanDisk {
            path: path.to_string(),
            max_depth,
            include_hidden: true,
        };
        if let Some(evt) = self.try_agent_rpc(&req, |ev| {
            if let AgentEvent::ScanProgress {
                files,
                bytes,
                current_path,
            } = ev
            {
                on_progress(*files, *bytes, current_path);
            }
        })? {
            match evt {
                AgentEvent::ScanComplete { tree, .. } => return Ok((tree, true)),
                AgentEvent::Error { message } => bail!("{message}"),
                _ => {}
            }
        }

        let tree = self.scan_disk_posix_fallback(path, max_depth)?;
        Ok((tree, false))
    }

    fn scan_disk_posix_fallback(&self, path: &str, max_depth: usize) -> Result<DiskTree> {
        let script = format!(
            "IFS= read -r TARGET; eval TARGET=\"$TARGET\"; [ -d \"$TARGET\" ] || exit 2; printf 'ROOT:%s\\n' \"$TARGET\"; du -k -d {max_depth} \"$TARGET\" 2>/dev/null || du -k \"$TARGET\" 2>/dev/null",
            max_depth = max_depth.min(8)
        );
        let mut cmd = self.base_ssh_command();
        cmd.arg(script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().context("Failed to spawn ssh du fallback")?;
        if let Some(mut stdin) = child.stdin.take() {
            writeln!(stdin, "{path}")?;
        }
        let output = child.wait_with_output()?;
        if !output.status.success() && output.stdout.is_empty() {
            let err = String::from_utf8_lossy(&output.stderr);
            bail!("Remote scan failed: {}", err.trim());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parse_du_output(path, &stdout))
    }

    pub fn poll_telemetry(&self) -> Result<(TelemetrySnapshot, bool)> {
        if let Some(evt) = self.try_agent_rpc(&AgentRequest::Telemetry, |_| {})? {
            match evt {
                AgentEvent::Telemetry { snapshot } => return Ok((snapshot, true)),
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
        if !output.status.success() && output.stdout.is_empty() {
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
        if let Some(evt) = self.try_agent_rpc(&req, |_| {})? {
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

    pub fn delete_paths(&self, paths: &[String], permanent: bool) -> Result<ActionOutcome> {
        for p in paths {
            if let SafetyVerdict::Protected(reason) = evaluate_path_safety(p, None) {
                return Ok(ActionOutcome {
                    ok: false,
                    message: format!("Blocked protected remote path '{p}': {reason}"),
                    freed_bytes: 0,
                });
            }
        }
        let req = AgentRequest::DeletePaths {
            paths: paths.to_vec(),
            permanent,
        };
        self.perform_action(req)
    }

    pub fn signal_process(&self, proc_info: &ProcessInfo, force: bool) -> Result<ActionOutcome> {
        if let SafetyVerdict::Protected(reason) = evaluate_process_safety(proc_info) {
            return Ok(ActionOutcome {
                ok: false,
                message: format!("Blocked signaling remote PID {}: {reason}", proc_info.pid),
                freed_bytes: 0,
            });
        }
        let req = AgentRequest::SignalProcess {
            pid: proc_info.pid,
            force,
        };
        self.perform_action(req)
    }

    fn perform_action(&self, request: AgentRequest) -> Result<ActionOutcome> {
        match self.try_agent_rpc(&request, |_| {})? {
            Some(AgentEvent::ActionResult {
                ok,
                message,
                freed_bytes,
            }) => Ok(ActionOutcome {
                ok,
                message,
                freed_bytes,
            }),
            Some(AgentEvent::Error { message }) => bail!("{message}"),
            None => bail!("Remote changes require heft-agent on {}", self.target),
            _ => bail!("Unexpected response to remote action"),
        }
    }
}

pub fn parse_du_output(fallback_root: &str, text: &str) -> DiskTree {
    let mut resolved_root = fallback_root.to_string();
    let mut entries: Vec<(String, u64)> = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(root) = trimmed.strip_prefix("ROOT:") {
            resolved_root = root.trim().to_string();
            continue;
        }
        let mut parts = trimmed.splitn(2, '\t');
        let Some(kb_str) = parts.next() else { continue };
        let Some(path_str) = parts.next() else {
            continue;
        };
        let Ok(kb) = kb_str.trim().parse::<u64>() else {
            continue;
        };
        entries.push((path_str.trim().to_string(), kb.saturating_mul(1024)));
    }

    let mut tree = DiskTree::new(&resolved_root);
    let mut dir_map: HashMap<String, NodeId> = HashMap::new();
    dir_map.insert(tree.root_path.clone(), tree.root);

    entries.sort_by_key(|(p, _)| p.len());

    let mut reported_sizes: HashMap<String, u64> = HashMap::new();
    for (p, sz) in &entries {
        reported_sizes.insert(p.clone(), *sz);
    }

    for (path, size) in entries {
        if path == tree.root_path {
            continue;
        }
        let rel = path
            .strip_prefix(&tree.root_path)
            .unwrap_or(&path)
            .trim_start_matches('/');
        if rel.is_empty() {
            continue;
        }
        let mut cur_parent = tree.root;
        let mut cur_path = tree.root_path.clone();
        let segments: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
        for (idx, seg) in segments.iter().enumerate() {
            cur_path = if cur_path == "/" {
                format!("/{seg}")
            } else {
                format!("{cur_path}/{seg}")
            };
            if let Some(&id) = dir_map.get(&cur_path) {
                cur_parent = id;
            } else {
                let is_last = idx + 1 == segments.len();
                let sz = if is_last { size } else { 0 };
                let id = tree.add_child(
                    cur_parent,
                    (*seg).to_string(),
                    NodeKind::Dir,
                    heft_core::tree::EntryStats {
                        logical_size: sz,
                        allocated_size: sz,
                        file_count: 1,
                        mtime: 0,
                    },
                );
                dir_map.insert(cur_path.clone(), id);
                cur_parent = id;
            }
        }
    }

    let ids: Vec<NodeId> = (0..tree.nodes.len() as NodeId).collect();
    for id in ids {
        let children = tree.children(id);
        if children.is_empty() {
            continue;
        }
        let path = tree.full_path(id);
        if let Some(&inclusive) = reported_sizes.get(&path) {
            let child_sum: u64 = children
                .iter()
                .map(|&c| {
                    reported_sizes
                        .get(&tree.full_path(c))
                        .copied()
                        .unwrap_or(tree.get(c).allocated_size)
                })
                .sum();
            let own = inclusive.saturating_sub(child_sum);
            if own > 0 {
                tree.add_child(
                    id,
                    "(files)".into(),
                    NodeKind::File,
                    heft_core::tree::EntryStats {
                        logical_size: own,
                        allocated_size: own,
                        file_count: 1,
                        mtime: 0,
                    },
                );
            }
        }
    }
    tree.finalize_sizes();
    tree
}

fn parse_posix_telemetry(host_id: &str, label: &str, text: &str) -> TelemetrySnapshot {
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
            id: host_id.to_string(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_du_output_avoids_double_counting() {
        let sample =
            "ROOT:/Users/example/demo\n100\t/Users/example/demo/sub\n150\t/Users/example/demo\n";
        let tree = parse_du_output("/Users/example/demo", sample);
        assert_eq!(tree.total_bytes(), 150 * 1024);
    }
}

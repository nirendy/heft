mod listing;
mod session;
mod telemetry;
use crate::provision::{AgentUse, select_agent};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use heft_core::HostId;
use heft_core::dupes::DuplicateReport;
use heft_core::protocol::{AgentEvent, AgentRequest};
use heft_core::resources::{
    CpuSnapshot, DiskVolumeInfo, HostInfo, MemorySnapshot, ProcessInfo, TelemetryDetail,
    TelemetrySnapshot,
};
pub(crate) use session::AgentSession;

use heft_core::action::{Action, ActionError, ActionOutcome, ActionProgress};
use heft_core::tree::{DiskTree, NodeId, NodeKind};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

const CANCEL_CHECK: std::time::Duration = std::time::Duration::from_millis(100);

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
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=accept-new",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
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

    fn try_agent_rpc<F>(&self, req: &AgentRequest, on_event: F) -> Result<Option<AgentEvent>>
    where
        F: FnMut(&AgentEvent),
    {
        ask_agent(self.agent_command(AgentUse::Inspect), req, None, on_event)
    }

    pub fn scan_disk<F>(
        &self,
        path: &str,
        max_depth: usize,
        include_hidden: bool,
        mut on_progress: F,
    ) -> Result<(DiskTree, bool)>
    where
        F: FnMut(u64, u64, &str),
    {
        let req = AgentRequest::ScanDisk {
            path: path.to_string(),
            max_depth,
            include_hidden,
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

        anyhow::ensure!(
            include_hidden,
            "excluding hidden entries requires the remote agent"
        );
        let tree = self.scan_disk_posix_fallback(path, max_depth)?;
        Ok((tree, false))
    }

    fn scan_disk_posix_fallback(&self, path: &str, max_depth: usize) -> Result<DiskTree> {
        const SCAN: &str = r#"IFS= read -r DEPTH || exit 2
IFS= read -r TARGET || exit 2
case "$TARGET" in
  '~') TARGET="$HOME" ;;
  '~/'*) TARGET="$HOME/${TARGET#??}" ;;
  -*) TARGET="./$TARGET" ;;
esac
[ -d "$TARGET" ] || exit 2
printf 'ROOT:%s\n' "$TARGET"
du -k -d "$DEPTH" "$TARGET" 2>/dev/null || du -k "$TARGET" 2>/dev/null"#;
        if path.contains(['\n', '\r', '\0']) {
            bail!("Unsupported path for line-based remote scan");
        }
        let mut cmd = self.base_ssh_command();
        cmd.arg(SCAN)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().context("Failed to spawn ssh du fallback")?;
        if let Some(mut stdin) = child.stdin.take() {
            writeln!(stdin, "{}\n{path}", max_depth.min(8))?;
        }
        let output = child.wait_with_output()?;
        if !output.status.success() && output.stdout.is_empty() {
            let err = String::from_utf8_lossy(&output.stderr);
            bail!("Remote scan failed: {}", err.trim());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parse_du_output(path, &stdout))
    }

    fn telemetry_posix_fallback(&self, detail: TelemetryDetail) -> Result<TelemetrySnapshot> {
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
if [ "$detail" = full ]; then
  ps -axo pid=,ppid=,pcpu=,rss=,user=,comm= 2>/dev/null | head -n 150 || true
fi
"#;
        let mut cmd = self.base_ssh_command();
        let detail = if detail == TelemetryDetail::Full {
            "full"
        } else {
            "summary"
        };
        cmd.arg(format!("detail={detail}\n{PROBE}"));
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

    pub(crate) fn execute(&self, action: Action, progress: &ActionProgress) -> ActionOutcome {
        action.check_remote()?;
        run_action(self.agent_command(AgentUse::Modify), action, progress)
    }

    fn agent_command(&self, usage: AgentUse) -> Command {
        let lookup = select_agent(usage);
        let mut command = self.base_ssh_command();
        command.arg(format!(
            r#"{lookup}
[ -n "$agent" ] || exit 127
exec "$agent" --agent --stdio"#
        ));
        command
    }
}

fn run_action(command: Command, action: Action, progress: &ActionProgress) -> ActionOutcome {
    let request = AgentRequest::Execute { action };
    let on_event = |event: &AgentEvent| {
        if let AgentEvent::ActionProgress { amount } = event {
            progress.report(*amount);
        }
    };
    match ask_agent(command, &request, Some(progress), on_event) {
        Ok(Some(AgentEvent::ActionResult { outcome })) => outcome,
        Ok(Some(AgentEvent::Error { .. })) => Err(ActionError::AgentOutdated),
        Ok(None) => Err(ActionError::AgentRequired),
        _ => Err(ActionError::Unconfirmed),
    }
}

fn ask_agent(
    mut command: Command,
    request: &AgentRequest,
    running: Option<&ActionProgress>,
    on_event: impl FnMut(&AgentEvent),
) -> Result<Option<AgentEvent>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Failed to launch ssh")?;
    let mut stdin = child.stdin.take().context("Missing ssh stdin")?;
    writeln!(stdin, "{}", serde_json::to_string(request)?)?;
    let stdout = child.stdout.take().context("Missing ssh stdout")?;
    let final_event = std::thread::scope(|scope| {
        let (answered, wait) = std::sync::mpsc::channel::<()>();
        if let Some(progress) = running {
            scope.spawn(move || {
                use std::sync::mpsc::RecvTimeoutError::Timeout;
                while !progress.is_cancelled() && wait.recv_timeout(CANCEL_CHECK) == Err(Timeout) {}
                drop(stdin);
            });
        } else {
            drop(stdin);
        }
        let event = read_answer(BufReader::new(stdout), on_event);
        drop(answered);
        event
    })?;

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

    Ok(Some(
        final_event.context("Agent exited without a response")?,
    ))
}

fn read_answer(
    output: impl BufRead,
    mut on_event: impl FnMut(&AgentEvent),
) -> Result<Option<AgentEvent>> {
    for line in output.lines() {
        let line = line?;
        if let Ok(event) = serde_json::from_str::<AgentEvent>(&line) {
            on_event(&event);
            if !matches!(
                event,
                AgentEvent::ScanProgress { .. } | AgentEvent::ActionProgress { .. }
            ) {
                return Ok(Some(event));
            }
        } else if serde_json::from_str::<serde_json::Value>(&line)
            .is_ok_and(|value| value["type"] == "ActionResult")
        {
            return Ok(None);
        }
    }
    Ok(None)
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

fn parse_df_volume(line: &str) -> Option<DiskVolumeInfo> {
    line.match_indices('%').find_map(|(idx, _)| {
        let mount = line[idx + 1..].trim_start();
        if !mount.starts_with('/') {
            return None;
        }
        let mut prefix = &line[..idx];
        let mut number = || {
            let (rest, field) = prefix.trim_end().rsplit_once(char::is_whitespace)?;
            prefix = rest;
            field.parse::<u64>().ok()
        };
        let _percent = number()?;
        let available = number()?;
        let used = number()?;
        let total = number()?;
        (total > 0).then(|| DiskVolumeInfo {
            name: prefix.trim().to_owned(),
            mount_point: mount.to_owned(),
            fs_type: "remote".to_owned(),
            total_bytes: total.saturating_mul(1024),
            used_bytes: used.saturating_mul(1024),
            available_bytes: available.saturating_mul(1024),
        })
    })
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

    let volumes = df_lines.into_iter().filter_map(parse_df_volume).collect();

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
                network: None,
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
        network: None,
        volumes,
        processes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_volumes_preserve_spaces_and_match_path_components() {
        let sample = parse_posix_telemetry(
            &HostId::ssh("test"),
            "test",
            "===DF===\nFilesystem 1024-blocks Used Available Capacity Mounted on\n\
             /dev/root 100 30 60 33% /\n\
             /dev/disk 40 20 20 50% /Volumes/My Drive\n",
        );
        let drive = sample.volume_for_path("/Volumes/My Drive/photos").unwrap();
        assert_eq!(drive.mount_point, "/Volumes/My Drive");
        let root = sample.volume_for_path("/Volumes/My Drive2").unwrap();
        assert_eq!(root.mount_point, "/");
    }

    #[cfg(unix)]
    #[test]
    fn a_remote_copy_reports_progress_stops_on_request_and_knows_old_agents() {
        use heft_core::action::{ActionReport, CopiedAmount, PlacementChange, PlacementReport};
        let ask = |script: &str, cancel: bool| {
            let progress = ActionProgress::new();
            if cancel {
                progress.cancel();
            }
            let mut agent = Command::new("sh");
            agent.arg("-c").arg(script);
            let amount = CopiedAmount {
                files: 1,
                bytes: 2,
                total_files: 3,
                total_bytes: 4,
            };
            let outcome = Ok(ActionReport::Placed(
                PlacementReport::new(PlacementChange::Copied, Vec::new(), Vec::new(), true)
                    .unwrap(),
            ));
            let line = |event| serde_json::to_string(&event).unwrap();
            agent.env("PROGRESS", line(AgentEvent::ActionProgress { amount }));
            agent.env("RESULT", line(AgentEvent::ActionResult { outcome }));
            let action = Action::CreateFolder {
                folder: "/".into(),
                name: "new".into(),
            };
            let outcome = run_action(agent, action, &progress);
            (outcome, progress.amount() == amount)
        };
        let until_input_closes = r#"read -r request
            echo "$PROGRESS"
            cat > /dev/null
            echo "$RESULT""#;
        assert!(matches!(
            ask(until_input_closes, true),
            (Ok(ActionReport::Placed(report)), true) if report.cancelled()
        ));
        let invalid = r#"read -r request
            echo '{"type":"ActionResult","outcome":{"Ok":{"placed":{}}}}'
            echo "$RESULT""#;
        assert!(matches!(
            ask(invalid, false),
            (Err(ActionError::Unconfirmed), false)
        ));
        let old = r#"read -r request; echo '{"type":"Error","message":"unknown variant `create_folder`"}'"#;
        assert!(matches!(
            ask(old, false),
            (Err(ActionError::AgentOutdated), false)
        ));
        assert!(matches!(
            ask("read -r request; exit 127", false),
            (Err(ActionError::AgentRequired), false)
        ));
        assert!(matches!(
            ask("read -r request; exit 1", false),
            (Err(ActionError::Unconfirmed), false)
        ));
    }

    #[test]
    fn test_parse_du_output_avoids_double_counting() {
        let sample =
            "ROOT:/Users/example/demo\n100\t/Users/example/demo/sub\n150\t/Users/example/demo\n";
        let tree = parse_du_output("/Users/example/demo", sample);
        assert_eq!(tree.total_bytes(), 150 * 1024);
    }
}

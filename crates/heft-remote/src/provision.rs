use crate::ssh::SshEndpoint;
use anyhow::{Context, Result, bail};
use heft_core::protocol::AGENT_VERSION;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

pub const REMOTE_AGENT_DIR: &str = "$HOME/.cache/heft";

pub fn remote_agent_rel_path() -> String {
    format!(".cache/heft/heft-agent-{}", env!("CARGO_PKG_VERSION"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentStatus {
    Unknown,
    Missing,
    Outdated(String),
    Newer(String),
    Installing(AgentPhase),
    Ready(String),
    Fallback(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTarget {
    pub os: &'static str,
    pub arch: &'static str,
    pub rust_triple: &'static str,
}

pub fn target_for_uname(uname: &str) -> Option<RemoteTarget> {
    let mut parts = uname.split_whitespace();
    let sys = parts.next()?.to_lowercase();
    let mach = parts.next()?.to_lowercase();

    match (sys.as_str(), mach.as_str()) {
        ("darwin", "arm64") | ("darwin", "aarch64") => Some(RemoteTarget {
            os: "macos",
            arch: "aarch64",
            rust_triple: "aarch64-apple-darwin",
        }),
        ("darwin", "x86_64") => Some(RemoteTarget {
            os: "macos",
            arch: "x86_64",
            rust_triple: "x86_64-apple-darwin",
        }),
        ("linux", "x86_64") | ("linux", "amd64") => Some(RemoteTarget {
            os: "linux",
            arch: "x86_64",
            rust_triple: "x86_64-unknown-linux-gnu",
        }),
        ("linux", "aarch64") | ("linux", "arm64") => Some(RemoteTarget {
            os: "linux",
            arch: "aarch64",
            rust_triple: "aarch64-unknown-linux-gnu",
        }),
        _ => None,
    }
}

fn local_matches(target: &RemoteTarget) -> bool {
    let local_os = std::env::consts::OS;
    let local_arch = std::env::consts::ARCH;
    target.os == local_os && target.arch == local_arch
}

fn find_local_binary(target: &RemoteTarget) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(|p| p.parent());

    if let Some(dir) = exe_dir {
        let arch_named = dir.join(format!("heft-agent-{}-{}", target.os, target.arch));
        if arch_named.is_file() {
            return Some(arch_named);
        }
        let nested = dir
            .join("agents")
            .join(format!("heft-agent-{}-{}", target.os, target.arch));
        if nested.is_file() {
            return Some(nested);
        }
    }

    if let Some(ws) = find_workspace_root() {
        let cross = ws
            .join("target")
            .join(target.rust_triple)
            .join("release")
            .join("heft-agent");
        if cross.is_file() {
            return Some(cross);
        }
    }

    if local_matches(target) {
        if let Some(dir) = exe_dir {
            let sibling_agent = dir.join("heft-agent");
            if sibling_agent.is_file() {
                return Some(sibling_agent);
            }
        }
        if let Some(self_exe) = exe
            && self_exe.is_file()
        {
            return Some(self_exe);
        }
    }

    None
}

fn find_workspace_root() -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("HEFT_SOURCE_DIR") {
        let p = PathBuf::from(env_dir);
        if p.join("crates").join("heft-agent").is_dir() {
            return Some(p);
        }
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent()?.parent()?.to_path_buf();
    if root.join("crates").join("heft-agent").is_dir() {
        Some(root)
    } else {
        None
    }
}

pub(crate) enum AgentUse {
    Inspect,
    Modify,
}

pub(crate) fn select_agent(usage: AgentUse) -> String {
    let check = match usage {
        AgentUse::Inspect => String::new(),
        AgentUse::Modify => format!(
            r#"[ "$("$candidate" --agent version 2>/dev/null)" = "{AGENT_VERSION}" ] || continue"#
        ),
    };
    let rel = remote_agent_rel_path();
    format!(
        r#"export PATH="$HOME/.local/share/mise/shims:$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
agent=
for candidate in "$HOME/{rel}" "$(command -v heft-agent)" "$HOME/.local/bin/heft-agent" "$HOME/.cargo/bin/heft-agent"; do
  [ -x "$candidate" ] || continue
  {check}
  agent="$candidate"
  break
done"#
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentPhase {
    Checking,
    Uploading,
    Building,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentOperation {
    Check,
    Install,
}

pub fn ensure_agent(
    endpoint: &SshEndpoint,
    operation: AgentOperation,
    on_status: &mut dyn FnMut(AgentPhase),
) -> Result<AgentStatus> {
    let (status, uname, cargo) = probe(endpoint)?;
    if operation == AgentOperation::Check
        || !matches!(status, AgentStatus::Missing | AgentStatus::Outdated(_))
    {
        return Ok(status);
    }
    install(endpoint, &uname, cargo, on_status)?;
    let (installed, _, _) = probe(endpoint)?;
    anyhow::ensure!(
        matches!(installed, AgentStatus::Ready(_)),
        "Remote agent verification failed"
    );
    Ok(installed)
}

fn probe(endpoint: &SshEndpoint) -> Result<(AgentStatus, String, bool)> {
    let lookup = select_agent(AgentUse::Modify);
    let script = format!(
        r#"{lookup}
uname -sm
if [ -n "$agent" ]; then
  printf 'CURRENT\n'
else
  sh -c 'for f in "$(command -v heft-agent)" "$HOME"/.cache/heft/heft-agent-[0-9]*; do
    [ -f "$f" ] && [ -x "$f" ] || continue
    case "$f" in *.tmp*) continue ;; esac
    "$f" --agent version </dev/null 2>/dev/null || :
  done'
fi
if command -v cargo >/dev/null 2>&1; then echo HAVE_CARGO; fi"#
    );
    let out = endpoint
        .base_ssh_command()
        .arg(script)
        .output()
        .context("SSH probe failed")?;
    anyhow::ensure!(
        out.status.success(),
        "SSH: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    let text = std::str::from_utf8(&out.stdout)?;
    let mut lines = text.lines();
    let uname = lines
        .next()
        .context("Missing remote platform")?
        .trim()
        .to_owned();
    let status = installed_status(lines.clone())?;
    Ok((status, uname, lines.any(|line| line == "HAVE_CARGO")))
}

fn installed_status<'a>(lines: impl Iterator<Item = &'a str>) -> Result<AgentStatus> {
    let mut latest = None;
    for line in lines {
        if line == "CURRENT" {
            return Ok(AgentStatus::Ready(env!("CARGO_PKG_VERSION").into()));
        }
        if let Some(value) = line.strip_prefix("heft-agent ") {
            let version = semver::Version::parse(value)?;
            latest =
                Some(latest.map_or(version.clone(), |prior: semver::Version| prior.max(version)));
        }
    }
    Ok(match latest {
        None => AgentStatus::Missing,
        Some(v) if v > semver::Version::parse(env!("CARGO_PKG_VERSION"))? => {
            AgentStatus::Newer(v.to_string())
        }
        Some(v) => AgentStatus::Outdated(v.to_string()),
    })
}

fn install(
    endpoint: &SshEndpoint,
    uname: &str,
    cargo: bool,
    on_status: &mut dyn FnMut(AgentPhase),
) -> Result<()> {
    let rel = remote_agent_rel_path();
    let target = target_for_uname(uname).context("Unsupported remote platform")?;
    if let Some(local_bin) = find_local_binary(&target) {
        on_status(AgentPhase::Uploading);
        upload_binary(endpoint, &local_bin, &rel)?;
    } else if cargo && let Some(ws_root) = find_workspace_root() {
        on_status(AgentPhase::Building);
        remote_cargo_build(endpoint, &ws_root, &rel)?;
    } else {
        bail!("No agent available for {uname}");
    }
    Ok(())
}

fn upload_binary(endpoint: &SshEndpoint, local_bin: &Path, rel_dest: &str) -> Result<String> {
    let bytes = std::fs::read(local_bin)
        .with_context(|| format!("Reading local binary {}", local_bin.display()))?;

    let remote_script = format!(
        r#"set -e
mkdir -p "{REMOTE_AGENT_DIR}"
TMP="$HOME/{rel_dest}.tmp.$$"
cat > "$TMP"
chmod +x "$TMP"
[ "$("$TMP" --agent version)" = "{AGENT_VERSION}" ]
mv "$TMP" "$HOME/{rel_dest}"
printf '%s\n' "$HOME/{rel_dest}""#
    );

    let mut cmd = endpoint.base_ssh_command();
    cmd.arg(remote_script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().context("Spawning ssh binary upload")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(&bytes)?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("Binary upload failed: {}", err.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn remote_cargo_build(endpoint: &SshEndpoint, ws_root: &Path, rel_dest: &str) -> Result<String> {
    let staging = tempfile::tempdir()?;
    let stage_root = staging.path();

    let root_toml = std::fs::read_to_string(ws_root.join("Cargo.toml"))?;
    let headless_toml = headless_workspace_manifest(&root_toml);
    std::fs::write(stage_root.join("Cargo.toml"), headless_toml)?;
    if ws_root.join("Cargo.lock").is_file() {
        let _ = std::fs::copy(ws_root.join("Cargo.lock"), stage_root.join("Cargo.lock"));
    }

    let crates_dst = stage_root.join("crates");
    std::fs::create_dir_all(&crates_dst)?;
    for crate_name in [
        "heft-config",
        "heft-core",
        "heft-lenses",
        "heft-scanner",
        "heft-agent",
    ] {
        copy_dir_filtered(
            &ws_root.join("crates").join(crate_name),
            &crates_dst.join(crate_name),
        )?;
    }

    let tar_out = std::process::Command::new("tar")
        .arg("-czf")
        .arg("-")
        .arg("-C")
        .arg(stage_root)
        .arg(".")
        .output()
        .context("Packaging headless source archive")?;
    if !tar_out.status.success() {
        bail!("tar failed: {}", String::from_utf8_lossy(&tar_out.stderr));
    }

    let remote_script = format!(
        r#"set -e
export PATH="$HOME/.local/share/mise/shims:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
mkdir -p "{REMOTE_AGENT_DIR}"
BUILD_DIR="$HOME/.cache/heft/build-$$"
mkdir -p "$BUILD_DIR"
trap 'rm -rf "$BUILD_DIR"' EXIT
tar -xzf - -C "$BUILD_DIR"
cd "$BUILD_DIR"
cargo build --release --bin heft-agent >&2
cp target/release/heft-agent "$HOME/{rel_dest}.tmp"
chmod +x "$HOME/{rel_dest}.tmp"
[ "$("$HOME/{rel_dest}.tmp" --agent version)" = "{AGENT_VERSION}" ]
mv "$HOME/{rel_dest}.tmp" "$HOME/{rel_dest}"
printf '%s\n' "$HOME/{rel_dest}""#
    );

    let mut cmd = endpoint.base_ssh_command();
    cmd.arg(remote_script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().context("Spawning ssh remote build")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(&tar_out.stdout)?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{}", err.lines().last().unwrap_or("cargo build failed"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn headless_workspace_manifest(original: &str) -> String {
    let mut out = String::new();
    let mut in_members = false;
    for line in original.lines() {
        if line.trim_start().starts_with("members = [") {
            in_members = true;
            out.push_str(
                "members = [\n    \"crates/heft-config\",\n    \"crates/heft-core\",\n    \"crates/heft-lenses\",\n    \"crates/heft-scanner\",\n    \"crates/heft-agent\",\n]\n",
            );
            continue;
        }
        if in_members {
            if line.trim() == "]" {
                in_members = false;
            }
            continue;
        }
        if line.trim_start().starts_with("heft-remote =")
            || line.trim_start().starts_with("heft-ui =")
        {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn copy_dir_filtered(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == "target" || name == ".git" {
            continue;
        }
        let p = entry.path();
        let target = dst.join(&name);
        if p.is_dir() {
            copy_dir_filtered(&p, &target)?;
        } else {
            std::fs::copy(&p, &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_agent_is_not_missing_or_current() {
        let observed = installed_status(["heft-agent 0.1.0", "HAVE_CARGO"].into_iter()).unwrap();
        assert_eq!(observed, AgentStatus::Outdated("0.1.0".into()));
        assert_eq!(
            installed_status(["CURRENT"].into_iter()).unwrap(),
            AgentStatus::Ready(env!("CARGO_PKG_VERSION").into())
        );
    }

    #[test]
    fn test_target_for_uname() {
        let m1 = target_for_uname("Darwin arm64").unwrap();
        assert_eq!(m1.rust_triple, "aarch64-apple-darwin");

        let intel_mac = target_for_uname("Darwin x86_64").unwrap();
        assert_eq!(intel_mac.rust_triple, "x86_64-apple-darwin");

        let linux_x64 = target_for_uname("Linux x86_64").unwrap();
        assert_eq!(linux_x64.rust_triple, "x86_64-unknown-linux-gnu");

        let linux_arm = target_for_uname("Linux aarch64").unwrap();
        assert_eq!(linux_arm.rust_triple, "aarch64-unknown-linux-gnu");

        assert!(target_for_uname("FreeBSD amd64").is_none());
    }

    #[test]
    fn test_headless_workspace_manifest_strips_gui_members() {
        let sample = "[workspace]\nmembers = [\n    \"crates/heft-config\",\n    \"crates/heft-core\",\n    \"crates/heft-app\",\n]\n[workspace.dependencies]\nheft-ui = { path = \"crates/heft-ui\" }\nheft-core = { path = \"crates/heft-core\" }\n";
        let headless = headless_workspace_manifest(sample);
        assert!(!headless.contains("heft-app"));
        assert!(!headless.contains("heft-ui"));
        assert!(headless.contains("crates/heft-agent"));
    }
}

use crate::ssh::SshEndpoint;
use anyhow::{Context, Result, bail};
use heft_core::protocol::AGENT_VERSION;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const REMOTE_AGENT_DIR: &str = "$HOME/.cache/heft";

pub fn remote_agent_rel_path() -> String {
    format!(".cache/heft/heft-agent-{}", env!("CARGO_PKG_VERSION"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentStatus {
    Unknown,
    Installing(String),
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
            rust_triple: "x86_64-unknown-linux-musl",
        }),
        ("linux", "aarch64") | ("linux", "arm64") => Some(RemoteTarget {
            os: "linux",
            arch: "aarch64",
            rust_triple: "aarch64-unknown-linux-musl",
        }),
        _ => None,
    }
}

fn local_matches(target: &RemoteTarget) -> bool {
    let local_os = std::env::consts::OS;
    let local_arch = std::env::consts::ARCH;
    target.os == local_os && target.arch == local_arch
}

fn shipped_agent(exe_dir: &Path, target: &RemoteTarget) -> Option<PathBuf> {
    let name = format!("heft-agent-{}-{}", target.os, target.arch);
    let folders = ["", "agents", "../Resources/agents"];
    let mut files = folders
        .map(|folder| exe_dir.join(folder).join(&name))
        .into_iter();
    files.find(|file| file.is_file())
}

fn find_local_binary(target: &RemoteTarget) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(|p| p.parent());

    if let Some(shipped) = exe_dir.and_then(|dir| shipped_agent(dir, target)) {
        return Some(shipped);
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
        if p.join(AGENT_PACKAGE).is_dir() {
            return Some(p);
        }
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent()?.parent()?.to_path_buf();
    if root.join(AGENT_PACKAGE).is_dir() {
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
older=$(ls -t "$HOME/.cache/heft" 2>/dev/null | sed -n "s|^heft-agent-[0-9.]*$|$HOME/.cache/heft/&|p")
for candidate in "$HOME/{rel}" $older "$(command -v heft-agent)" "$HOME/.local/bin/heft-agent" "$HOME/.cargo/bin/heft-agent"; do
  [ -x "$candidate" ] || continue
  {check}
  agent="$candidate"
  break
done"#
    )
}

pub fn ensure_agent(
    endpoint: &SshEndpoint,
    on_status: &mut dyn FnMut(&str),
) -> Result<AgentStatus> {
    let rel = remote_agent_rel_path();
    let lookup = select_agent(AgentUse::Modify);
    let probe_script = format!(
        r#"{lookup}
uname -sm
if [ -n "$agent" ]; then
  echo "HAVE_PATH:$agent"
fi
if command -v cargo >/dev/null 2>&1; then
  echo "HAVE_CARGO"
fi"#
    );

    on_status("Probing remote host…");
    let mut cmd = endpoint.base_ssh_command();
    cmd.arg(probe_script);
    let out = cmd.output().context("SSH probe failed")?;
    if !out.status.success() && out.stdout.is_empty() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("SSH probe error: {}", err.trim());
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut lines = stdout.lines();
    let uname = lines.next().unwrap_or("").trim().to_string();
    let flags: Vec<&str> = lines.map(str::trim).collect();

    for f in &flags {
        if let Some(p) = f.strip_prefix("HAVE_PATH:") {
            return Ok(AgentStatus::Ready(p.to_string()));
        }
    }

    let Some(target) = target_for_uname(&uname) else {
        return Ok(AgentStatus::Fallback(format!(
            "Unsupported remote target '{uname}' — using POSIX fallback"
        )));
    };

    if let Some(local_bin) = find_local_binary(&target) {
        on_status(&format!("Uploading agent ({}/{})…", target.os, target.arch));
        match upload_binary(endpoint, &local_bin, &rel) {
            Ok(remote_path) => return Ok(AgentStatus::Ready(remote_path)),
            Err(err) => {
                on_status(&format!("Upload retry ({err})…"));
            }
        }
    }

    if flags.contains(&"HAVE_CARGO")
        && let Some(ws_root) = find_workspace_root()
    {
        on_status(&format!(
            "Building agent on {} ({}/{})…",
            endpoint.label, target.os, target.arch
        ));
        match remote_cargo_build(endpoint, &ws_root, &rel) {
            Ok(remote_path) => return Ok(AgentStatus::Ready(remote_path)),
            Err(err) => {
                return Ok(AgentStatus::Fallback(format!(
                    "Remote build failed ({err}) — using POSIX fallback"
                )));
            }
        }
    }

    Ok(AgentStatus::Fallback(format!(
        "No matching binary or remote cargo for {}/{} — using POSIX fallback",
        target.os, target.arch
    )))
}

const REMOVE_UNUSED_AGENTS: &str = r#"cd "$HOME/.cache/heft" || exit 0
while IFS= read -r name; do
  for attempt in 1 2 3; do
    pgrep -f "heft/$name" >/dev/null 2>&1
    if [ $? -eq 1 ]; then
      rm -f "$name"
      break
    fi
    sleep 1
  done
done"#;

fn outdated_agents(listing: &str) -> Vec<&str> {
    fn version(text: &str) -> Option<[u64; 3]> {
        let numbers: Result<Vec<u64>, _> = text.split('.').map(str::parse).collect();
        numbers.ok()?.try_into().ok()
    }
    let current = version(env!("CARGO_PKG_VERSION"));
    listing
        .lines()
        .filter(|name| {
            let found = name.strip_prefix("heft-agent-").and_then(version);
            found.is_some() && found < current
        })
        .collect()
}

pub(crate) fn remove_outdated_agents(endpoint: &SshEndpoint) -> Result<()> {
    let mut list = endpoint.base_ssh_command();
    let listing = list.arg(format!(r#"ls "{REMOTE_AGENT_DIR}""#)).output()?;
    let listing = String::from_utf8_lossy(&listing.stdout);
    let outdated = outdated_agents(&listing);
    if outdated.is_empty() {
        return Ok(());
    }
    let mut remove = endpoint.base_ssh_command();
    remove.arg(REMOVE_UNUSED_AGENTS);
    feed(remove, &outdated)
}

fn feed(mut command: Command, names: &[&str]) -> Result<()> {
    let mut child = command.stdin(Stdio::piped()).spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        for name in names {
            writeln!(stdin, "{name}")?;
        }
    }
    child.wait()?;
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

    for package in HEADLESS_PACKAGES {
        copy_dir_filtered(&ws_root.join(package), &stage_root.join(package))?;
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

const AGENT_PACKAGE: &str = "apps/agent";
const HEADLESS_PACKAGES: &[&str] = &[
    AGENT_PACKAGE,
    "crates/heft-cli",
    "crates/heft-config",
    "crates/heft-core",
    "crates/heft-lenses",
    "crates/heft-scanner",
    "crates/heft-remote",
    "crates/heft-application",
];

fn headless_workspace_manifest(original: &str) -> String {
    let mut out = String::new();
    let mut in_members = false;
    for line in original.lines() {
        if line.trim_start().starts_with("members = [") {
            in_members = true;
            out.push_str("members = [\n");
            for package in HEADLESS_PACKAGES {
                out.push_str(&format!("    \"{package}\",\n"));
            }
            out.push_str("]\n");
            continue;
        }
        if in_members {
            if line.trim() == "]" {
                in_members = false;
            }
            continue;
        }
        let left_out = line
            .split_once("path = \"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .is_some_and(|(package, _)| !HEADLESS_PACKAGES.contains(&package));
        if left_out {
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
    fn test_target_for_uname() {
        let m1 = target_for_uname("Darwin arm64").unwrap();
        assert_eq!(m1.rust_triple, "aarch64-apple-darwin");

        let intel_mac = target_for_uname("Darwin x86_64").unwrap();
        assert_eq!(intel_mac.rust_triple, "x86_64-apple-darwin");

        let linux_x64 = target_for_uname("Linux x86_64").unwrap();
        assert_eq!(linux_x64.rust_triple, "x86_64-unknown-linux-musl");

        let linux_arm = target_for_uname("Linux aarch64").unwrap();
        assert_eq!(linux_arm.rust_triple, "aarch64-unknown-linux-musl");

        assert!(target_for_uname("FreeBSD amd64").is_none());
    }

    #[test]
    fn the_macos_app_carries_helpers_for_other_systems() {
        let app = tempfile::tempdir().unwrap();
        let (exe_dir, agents) = (
            app.path().join("MacOS"),
            app.path().join("Resources/agents"),
        );
        for folder in [&exe_dir, &agents] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(agents.join("heft-agent-linux-x86_64"), "").unwrap();
        let find = |uname| shipped_agent(&exe_dir, &target_for_uname(uname).unwrap());
        assert!(find("Linux x86_64").is_some());
        assert!(find("Linux aarch64").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn an_older_helper_still_reads_but_never_changes_files() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir()?;
        let folder = home.path().join(".cache/heft");
        std::fs::create_dir_all(&folder)?;
        for name in ["heft-agent-0.0.1", "heft-agent-0.0.2.tmp.77"] {
            let path = folder.join(name);
            std::fs::write(&path, "#!/bin/sh\necho heft-agent 0.0.1\n")?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
        let chosen = |usage| -> Result<String> {
            let script = format!("{}\nprintf '%s' \"$agent\"", select_agent(usage));
            let shell = std::process::Command::new("sh")
                .args(["-c", &script])
                .env("HOME", home.path())
                .output()?;
            Ok(String::from_utf8_lossy(&shell.stdout).into_owned())
        };
        assert!(chosen(AgentUse::Inspect)?.ends_with("/heft-agent-0.0.1"));
        assert!(!chosen(AgentUse::Modify)?.contains("0.0.1"));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn only_older_helpers_that_nothing_runs_are_removed() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir()?;
        let folder = home.path().join(".cache/heft");
        std::fs::create_dir_all(&folder)?;
        let current = format!("heft-agent-{}", env!("CARGO_PKG_VERSION"));
        let kept = ["heft-agent-0.0.2", "heft-agent-999.0.0", "notes", &current];
        for name in kept.iter().chain(&["heft-agent-0.0.1"]) {
            let path = folder.join(name);
            std::fs::write(&path, "#!/bin/sh\nread -r wait\n")?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
        let names = || -> Result<Vec<String>> {
            let files = std::fs::read_dir(&folder)?;
            let mut names = files
                .map(|file| Ok(file?.file_name().to_string_lossy().into_owned()))
                .collect::<Result<Vec<_>>>()?;
            names.sort();
            Ok(names)
        };
        let mut running = Command::new(folder.join("heft-agent-0.0.2"))
            .stdin(Stdio::piped())
            .spawn()?;
        let listing = names()?.join("\n");
        let mut shell = Command::new("sh");
        shell
            .args(["-c", REMOVE_UNUSED_AGENTS])
            .env("HOME", home.path());
        feed(shell, &outdated_agents(&listing))?;
        running.kill()?;
        running.wait()?;
        let mut kept = kept.map(str::to_owned);
        kept.sort();
        assert_eq!(names()?, kept);
        Ok(())
    }

    #[test]
    fn test_headless_workspace_manifest_strips_gui_members() {
        let headless = headless_workspace_manifest(include_str!("../../../Cargo.toml"));
        for name in ["heft-application", "heft-cli", "heft-remote"] {
            assert!(headless.contains(&format!("\"crates/{name}\",")));
            assert!(headless.contains(&format!("{name} = ")));
        }
        for name in ["heft-ui", "heft-menubar", "heft-window", "apps/macos"] {
            assert!(!headless.contains(name));
        }
        assert!(headless.contains("\"apps/agent\","));
    }
}

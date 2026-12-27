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
    DebugBuild(String),
    Unverified(String),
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

fn find_local_binary(target: &RemoteTarget) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let name = format!("heft-agent-{}-{}", target.os, target.arch);
    [
        dir.join(&name),
        dir.join("agents").join(&name),
        dir.join("../Resources/agents").join(&name),
    ]
    .into_iter()
    .find(|p| p.is_file())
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentOperation {
    Check,
    Install,
    ReplaceBuild,
}

pub fn ensure_agent(
    endpoint: &SshEndpoint,
    operation: AgentOperation,
    on_status: &mut dyn FnMut(&str),
) -> Result<AgentStatus> {
    let (status, uname, cargo) = probe(endpoint)?;
    let should_install = match operation {
        AgentOperation::Check => false,
        AgentOperation::Install => {
            matches!(status, AgentStatus::Missing | AgentStatus::Outdated(_))
        }
        AgentOperation::ReplaceBuild => matches!(
            status,
            AgentStatus::DebugBuild(_) | AgentStatus::Unverified(_)
        ),
    };
    if !should_install {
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
    let lookup = select_agent(AgentUse::Inspect);
    let script = format!(
        r#"{lookup}
uname -sm
if [ -n "$agent" ]; then
  "$agent" --agent version </dev/null || exit 1
  printf 'PROFILE %s\n' "$("$agent" --agent build-profile </dev/null 2>/dev/null || :)"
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
    let mut profile = None;
    for line in lines {
        if let Some(value) = line.strip_prefix("PROFILE ") {
            profile = Some(value);
        }
        if let Some(value) = line.strip_prefix("heft-agent ") {
            let version = semver::Version::parse(value)?;
            latest =
                Some(latest.map_or(version.clone(), |prior: semver::Version| prior.max(version)));
        }
    }
    Ok(match latest {
        None => AgentStatus::Missing,
        Some(v) if v.to_string() == env!("CARGO_PKG_VERSION") => match profile {
            Some("release") => AgentStatus::Ready(v.to_string()),
            Some("debug") => AgentStatus::DebugBuild(v.to_string()),
            _ => AgentStatus::Unverified(v.to_string()),
        },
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
    on_status: &mut dyn FnMut(&str),
) -> Result<()> {
    let rel = remote_agent_rel_path();
    let target = target_for_uname(uname);
    if let Some(binary) = target.as_ref().and_then(find_local_binary) {
        on_status("Uploading agent…");
        if upload_binary(endpoint, &binary, &rel)? {
            return Ok(());
        }
    }
    let local_error = if let Some(target) = target {
        on_status(&format!(
            "Building release for {} {}…",
            target.os, target.arch
        ));
        let staging = stage_sources()?;
        match build_local(staging.path(), &target) {
            Ok(binary) => {
                on_status("Uploading agent…");
                if upload_binary(endpoint, &binary, &rel)? {
                    return Ok(());
                }
                format!("{uname} rejected the cross-built release")
            }
            Err(err) => format!("{err:#}"),
        }
    } else {
        format!("No cross-build target for {uname}")
    };
    if !cargo {
        bail!(
            "Cannot build for {uname}: {local_error}. Native fallback requires Cargo on the remote host."
        );
    }
    on_status("Building release on remote host…");
    remote_cargo_build(endpoint, stage_sources()?.path(), &rel)
        .with_context(|| format!("Local build unavailable ({local_error}); native build failed"))?;
    Ok(())
}

fn stage_sources() -> Result<tempfile::TempDir> {
    const FILES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/agent_sources.rs"));
    let temp = tempfile::tempdir()?;
    std::fs::write(
        temp.path().join("Cargo.toml"),
        headless_workspace_manifest(include_str!("../../../Cargo.toml")),
    )?;
    for (name, bytes) in FILES {
        let path = temp.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, bytes)?;
    }
    Ok(temp)
}

fn build_local(root: &Path, target: &RemoteTarget) -> Result<PathBuf> {
    use std::process::Command;
    if target.os == "macos" && !cfg!(target_os = "macos") {
        bail!("Apple SDK required");
    }
    let mut paths = Vec::new();
    if let Some(home) = dirs::home_dir() {
        paths.push(home.join(".cargo/bin"));
    }
    paths.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(paths)?;
    let run = |cmd: &mut Command| -> Result<()> {
        let output = cmd
            .current_dir(root)
            .env("PATH", &path)
            .output()
            .with_context(|| format!("Starting {}", cmd.get_program().to_string_lossy()))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!(
                "{}: {}",
                target.rust_triple,
                stderr
                    .lines()
                    .rev()
                    .take(6)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
        Ok(())
    };
    if std::env::split_paths(&path).any(|p| p.join("rustup").is_file()) {
        std::fs::write(
            root.join("rust-toolchain.toml"),
            include_str!("../../../rust-toolchain.toml"),
        )?;
        run(Command::new("rustup").args(["target", "add", target.rust_triple]))?;
    }
    let mut cargo = Command::new("cargo");
    cargo.args([
        "build",
        "--release",
        "--bin",
        "heft-agent",
        "--target",
        target.rust_triple,
        "--target-dir",
        "target",
    ]);
    if target.os == "linux" {
        let key = target.rust_triple.to_ascii_uppercase().replace('-', "_");
        cargo.env(format!("CARGO_TARGET_{key}_LINKER"), "rust-lld");
    }
    run(&mut cargo)?;
    Ok(root
        .join("target")
        .join(target.rust_triple)
        .join("release/heft-agent"))
}

fn upload_binary(endpoint: &SshEndpoint, local_bin: &Path, rel_dest: &str) -> Result<bool> {
    let bytes = std::fs::read(local_bin)
        .with_context(|| format!("Reading local binary {}", local_bin.display()))?;

    let remote_script = format!(
        r#"set -e
mkdir -p "{REMOTE_AGENT_DIR}"
TMP="$HOME/{rel_dest}.tmp.$$"
trap 'rm -f "$TMP"' EXIT
cat > "$TMP"
chmod +x "$TMP"
[ "$("$TMP" --agent version)" = "{AGENT_VERSION}" ] || exit 78
[ "$("$TMP" --agent build-profile)" = release ] || exit 78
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
    if out.status.code() == Some(78) {
        return Ok(false);
    }
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("Binary upload failed: {}", err.trim());
    }
    Ok(true)
}

fn remote_cargo_build(endpoint: &SshEndpoint, stage_root: &Path, rel_dest: &str) -> Result<String> {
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
cargo build --release --target-dir target --bin heft-agent >&2
cp target/release/heft-agent "$HOME/{rel_dest}.tmp"
chmod +x "$HOME/{rel_dest}.tmp"
[ "$("$HOME/{rel_dest}.tmp" --agent version)" = "{AGENT_VERSION}" ]
[ "$("$HOME/{rel_dest}.tmp" --agent build-profile)" = release ]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_agent_is_not_missing_or_current() {
        let observed = installed_status(["heft-agent 0.1.0", "HAVE_CARGO"].into_iter()).unwrap();
        assert_eq!(observed, AgentStatus::Outdated("0.1.0".into()));
        assert_eq!(
            installed_status([AGENT_VERSION, "PROFILE release"].into_iter()).unwrap(),
            AgentStatus::Ready(env!("CARGO_PKG_VERSION").into())
        );
    }

    #[test]
    fn same_version_requires_a_verified_release() {
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(
            installed_status([AGENT_VERSION, "PROFILE debug"].into_iter()).unwrap(),
            AgentStatus::DebugBuild(version.into())
        );
        assert_eq!(
            installed_status([AGENT_VERSION, "PROFILE "].into_iter()).unwrap(),
            AgentStatus::Unverified(version.into())
        );
        assert_eq!(
            installed_status(["heft-agent 999.0.0", "PROFILE release"].into_iter()).unwrap(),
            AgentStatus::Newer("999.0.0".into())
        );
    }

    #[test]
    fn embedded_sources_are_standalone() {
        let stage = stage_sources().unwrap();
        for path in [
            "Cargo.lock",
            "crates/heft-agent/src/main.rs",
            "crates/heft-scanner/src/disk.rs",
        ] {
            assert!(stage.path().join(path).is_file());
        }
        assert!(!stage.path().join("crates/heft-app").exists());
    }

    #[test]
    #[ignore = "downloads Rust target and builds an optimized agent"]
    fn cross_build_embedded_agent() {
        let stage = stage_sources().unwrap();
        let target = target_for_uname(
            &std::env::var("HEFT_TEST_UNAME").unwrap_or_else(|_| "Linux x86_64".into()),
        )
        .unwrap();
        let binary = build_local(stage.path(), &target).unwrap();
        let bytes = std::fs::read(binary).unwrap();
        assert!(bytes.starts_with(b"\x7fELF"));
        assert_eq!(bytes[18], if target.arch == "aarch64" { 183 } else { 62 });
    }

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
    fn test_headless_workspace_manifest_strips_gui_members() {
        let sample = "[workspace]\nmembers = [\n    \"crates/heft-config\",\n    \"crates/heft-core\",\n    \"crates/heft-app\",\n]\n[workspace.dependencies]\nheft-ui = { path = \"crates/heft-ui\" }\nheft-core = { path = \"crates/heft-core\" }\n";
        let headless = headless_workspace_manifest(sample);
        assert!(!headless.contains("heft-app"));
        assert!(!headless.contains("heft-ui"));
        assert!(headless.contains("crates/heft-agent"));
    }
}

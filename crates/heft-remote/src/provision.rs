use crate::ssh::{SSH_FAILED, SshEndpoint};
use anyhow::{Context, Result, bail};
use heft_core::protocol::AGENT_VERSION;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use xxhash_rust::xxh3::xxh3_64;

pub const REMOTE_AGENT_DIR: &str = "$HOME/.cache/heft";

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct AgentBuild {
    target: &'static RemoteTarget,
    binary: PathBuf,
    name: String,
}

fn build_name(binary: &[u8]) -> String {
    format!("heft-agent-{VERSION}-{:016x}", xxh3_64(binary))
}

fn own_builds() -> &'static [AgentBuild] {
    static BUILDS: OnceLock<Vec<AgentBuild>> = OnceLock::new();
    BUILDS.get_or_init(|| {
        let found = TARGETS.iter().filter_map(|target| {
            let binary = find_local_binary(target)?;
            let name = build_name(&std::fs::read(&binary).ok()?);
            Some(AgentBuild {
                target,
                binary,
                name,
            })
        });
        found.collect()
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentStatus {
    Unknown,
    Installing(String),
    Ready(String),
    Outdated(Option<AgentProblem>),
    Missing(Option<AgentProblem>),
    Unreachable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentTask {
    Check,
    Update,
    Install,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentProblem {
    FolderNotWritable,
    DiskFull,
    HeftWasUpdated,
    Other(String),
}

impl AgentProblem {
    fn from_upload(stderr: &str) -> Self {
        let says = |text: &str| stderr.contains(text);
        if says("No space left on device") || says("Disk quota exceeded") {
            Self::DiskFull
        } else if says("Read-only file system") || says("Permission denied") {
            Self::FolderNotWritable
        } else {
            Self::Other(stderr.trim().to_owned())
        }
    }
}

impl From<anyhow::Error> for AgentProblem {
    fn from(error: anyhow::Error) -> Self {
        Self::Other(format!("{error:#}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTarget {
    pub os: &'static str,
    pub arch: &'static str,
    pub rust_triple: &'static str,
    unames: &'static [&'static str],
}

const TARGETS: &[RemoteTarget] = &[
    RemoteTarget {
        os: "macos",
        arch: "aarch64",
        rust_triple: "aarch64-apple-darwin",
        unames: &["Darwin arm64", "Darwin aarch64"],
    },
    RemoteTarget {
        os: "macos",
        arch: "x86_64",
        rust_triple: "x86_64-apple-darwin",
        unames: &["Darwin x86_64"],
    },
    RemoteTarget {
        os: "linux",
        arch: "x86_64",
        rust_triple: "x86_64-unknown-linux-musl",
        unames: &["Linux x86_64", "Linux amd64"],
    },
    RemoteTarget {
        os: "linux",
        arch: "aarch64",
        rust_triple: "aarch64-unknown-linux-musl",
        unames: &["Linux aarch64", "Linux arm64"],
    },
];

pub fn target_for_uname(uname: &str) -> Option<&'static RemoteTarget> {
    TARGETS
        .iter()
        .find(|target| target.unames.contains(&uname.trim()))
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
    select_agent_from(own_builds(), usage)
}

fn select_agent_from(builds: &[AgentBuild], usage: AgentUse) -> String {
    let own: String = builds
        .iter()
        .map(|build| {
            let unames = build.target.unames.join("\"|\"");
            format!("  \"{unames}\") own={} ;;\n", build.name)
        })
        .collect();
    let (others_allowed, check) = match usage {
        AgentUse::Inspect => ("true", String::new()),
        AgentUse::Modify => (
            r#"[ -z "$own" ]"#,
            format!(
                r#"[ "$("$candidate" --agent version 2>/dev/null)" = "{AGENT_VERSION}" ] || continue"#
            ),
        ),
    };
    format!(
        r#"export PATH="$HOME/.local/share/mise/shims:$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
own=
case "$(uname -sm)" in
{own}  *) ;;
esac
agent=
if [ -n "$own" ] && [ -x "{REMOTE_AGENT_DIR}/$own" ]; then
  agent="{REMOTE_AGENT_DIR}/$own"
elif {others_allowed}; then
  for candidate in $(ls -t "{REMOTE_AGENT_DIR}" 2>/dev/null | grep '^heft-agent-[0-9a-f.-]*$') "$(command -v heft-agent)" "$HOME/.local/bin/heft-agent" "$HOME/.cargo/bin/heft-agent"; do
    case "$candidate" in
      /*) ;;
      *) candidate="{REMOTE_AGENT_DIR}/$candidate" ;;
    esac
    [ -f "$candidate" ] && [ -x "$candidate" ] || continue
    {check}
    agent="$candidate"
    break
  done
fi"#
    )
}

pub fn ensure_agent(
    endpoint: &SshEndpoint,
    task: AgentTask,
    on_status: &mut dyn FnMut(&str),
) -> Result<AgentStatus> {
    let current = select_agent(AgentUse::Modify);
    let any = select_agent(AgentUse::Inspect);
    let probe_script = format!(
        r#"{current}
uname -sm
if [ -n "$agent" ]; then
  echo "CURRENT:$agent"
fi
{any}
if [ -n "$agent" ]; then
  echo "ANY:$agent"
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
        bail!("{}", err.trim());
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut lines = stdout.lines().map(str::trim);
    let uname = lines.next().unwrap_or_default();
    let found: Vec<&str> = lines.collect();
    let agent = |kind: &str| found.iter().find_map(|line| line.strip_prefix(kind));

    if let Some(path) = agent("CURRENT:") {
        return Ok(AgentStatus::Ready(path.to_string()));
    }
    let has_other = agent("ANY:").is_some();
    let wanted = match task {
        AgentTask::Check => false,
        AgentTask::Update => has_other,
        AgentTask::Install => true,
    };
    let problem = if wanted {
        let has_cargo = found.contains(&"HAVE_CARGO");
        match install_agent(endpoint, uname, has_cargo, on_status) {
            Ok(path) => return Ok(AgentStatus::Ready(path)),
            Err(problem) => Some(problem),
        }
    } else {
        None
    };
    Ok(if has_other {
        AgentStatus::Outdated(problem)
    } else {
        AgentStatus::Missing(problem)
    })
}

fn install_agent(
    endpoint: &SshEndpoint,
    uname: &str,
    has_cargo: bool,
    on_status: &mut dyn FnMut(&str),
) -> Result<String, AgentProblem> {
    let target =
        target_for_uname(uname).with_context(|| format!("Unsupported remote target '{uname}'"))?;
    let RemoteTarget { os, arch, .. } = target;

    if let Some(build) = own_builds().iter().find(|build| build.target == target) {
        on_status(&format!("Uploading agent ({os}/{arch})…"));
        return upload_build(endpoint, build);
    }
    if has_cargo && let Some(ws_root) = find_workspace_root() {
        on_status(&format!(
            "Building agent on {} ({os}/{arch})…",
            endpoint.label
        ));
        let rel = format!(".cache/heft/heft-agent-{VERSION}");
        let built = remote_cargo_build(endpoint, &ws_root, &rel);
        return Ok(built.context("Remote build failed")?);
    }
    Err(AgentProblem::Other(format!(
        "No matching binary or remote cargo for {os}/{arch}"
    )))
}

const REMOVE_UNUSED_AGENTS: &str = r#"cd "$HOME/.cache/heft" || exit 0
while IFS= read -r name; do
  for attempt in 1 2 3; do
    pgrep -f "heft/$name " >/dev/null 2>&1
    if [ $? -eq 1 ]; then
      rm -f "$name"
      break
    fi
    sleep 1
  done
done"#;

#[derive(PartialEq, PartialOrd)]
struct AgentVersion([u64; 3]);

fn read_name(name: &str) -> Option<(AgentVersion, Option<&str>)> {
    let name = name.strip_prefix("heft-agent-")?;
    let (version, build) = match name.split_once('-') {
        Some((version, build)) => (version, Some(build)),
        None => (name, None),
    };
    let numbers: Result<Vec<u64>, _> = version.split('.').map(str::parse).collect();
    let numbers = numbers.ok()?.try_into().ok()?;
    let is_build = |build: &str| build.chars().all(|c| c.is_ascii_hexdigit());
    build
        .is_none_or(is_build)
        .then_some((AgentVersion(numbers), build))
}

fn outdated_agents<'a>(listing: &'a str, current: &str) -> Vec<&'a str> {
    let own_version = read_name(&format!("heft-agent-{VERSION}")).map(|(version, _)| version);
    let replaces_builds = matches!(read_name(current), Some((_, Some(_))));
    listing
        .lines()
        .filter(|name| *name != current)
        .filter(|name| {
            let version = read_name(name).map(|(version, _)| version);
            version.is_some()
                && (version < own_version || (replaces_builds && version == own_version))
        })
        .collect()
}

pub(crate) fn remove_outdated_agents(endpoint: &SshEndpoint, current: &str) -> Result<()> {
    let mut list = endpoint.base_ssh_command();
    let listing = list.arg(format!(r#"ls "{REMOTE_AGENT_DIR}""#)).output()?;
    let listing = String::from_utf8_lossy(&listing.stdout);
    let current = current.rsplit('/').next().unwrap_or_default();
    let outdated = outdated_agents(&listing, current);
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

fn upload_build(endpoint: &SshEndpoint, build: &AgentBuild) -> Result<String, AgentProblem> {
    let bytes = std::fs::read(&build.binary)
        .with_context(|| format!("Reading local binary {}", build.binary.display()))?;
    if build_name(&bytes) != build.name {
        return Err(AgentProblem::HeftWasUpdated);
    }
    let rel_dest = format!(".cache/heft/{}", build.name);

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
    let mut stdin = child.stdin.take().context("Missing ssh stdin")?;
    let sent = stdin.write_all(&bytes);
    drop(stdin);
    let out = child
        .wait_with_output()
        .context("Waiting for ssh binary upload")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(match out.status.code() {
            Some(SSH_FAILED) => AgentProblem::Other(err.trim().to_owned()),
            _ => AgentProblem::from_upload(&err),
        });
    }
    sent.context("Sending the agent")?;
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
        let find = |uname| shipped_agent(&exe_dir, target_for_uname(uname).unwrap());
        assert!(find("Linux x86_64").is_some());
        assert!(find("Linux aarch64").is_none());
    }

    #[cfg(unix)]
    fn add_agent(folder: &Path, name: &str, script: &str) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let path = folder.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n"))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn another_build_still_reads_but_never_changes_files() -> Result<()> {
        let home = tempfile::tempdir()?;
        let folder = home.path().join(".cache/heft");
        std::fs::create_dir_all(&folder)?;
        let version = format!("echo heft-agent {VERSION}");
        let other = format!("heft-agent-{VERSION}");
        add_agent(&folder, &other, &version)?;
        add_agent(&folder, "heft-agent-0.0.2.tmp.77", &version)?;
        let own = [AgentBuild {
            target: TARGETS
                .iter()
                .find(|target| local_matches(target))
                .context("no agent for this system")?,
            binary: PathBuf::new(),
            name: build_name(b"new"),
        }];
        let chosen = |builds: &[AgentBuild], usage| -> Result<String> {
            let script = select_agent_from(builds, usage);
            let shell = Command::new("sh")
                .args(["-c", &format!("{script}\nprintf '%s' \"${{agent##*/}}\"")])
                .env("HOME", home.path())
                .output()?;
            Ok(String::from_utf8_lossy(&shell.stdout).into_owned())
        };
        assert_eq!(chosen(&own, AgentUse::Inspect)?, other);
        assert_eq!(chosen(&own, AgentUse::Modify)?, "");
        assert_eq!(chosen(&[], AgentUse::Modify)?, other);
        add_agent(&folder, &own[0].name, &version)?;
        assert_eq!(chosen(&own, AgentUse::Inspect)?, own[0].name);
        assert_eq!(chosen(&own, AgentUse::Modify)?, own[0].name);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn only_replaced_agents_that_nothing_runs_are_removed() -> Result<()> {
        let home = tempfile::tempdir()?;
        let folder = home.path().join(".cache/heft");
        std::fs::create_dir_all(&folder)?;
        let current = build_name(b"new");
        let running = build_name(b"running");
        let kept = [&current, &running, "heft-agent-999.0.0", "notes"];
        let replaced = [
            &format!("heft-agent-{VERSION}"),
            &build_name(b"old"),
            "heft-agent-0.0.1",
        ];
        for name in kept.iter().chain(&replaced) {
            add_agent(&folder, name, "read -r wait")?;
        }
        let names = || -> Result<Vec<String>> {
            let files = std::fs::read_dir(&folder)?;
            let mut names = files
                .map(|file| Ok(file?.file_name().to_string_lossy().into_owned()))
                .collect::<Result<Vec<_>>>()?;
            names.sort();
            Ok(names)
        };
        let mut session = Command::new(folder.join(&running))
            .arg("--agent")
            .stdin(Stdio::piped())
            .spawn()?;
        let listing = names()?.join("\n");
        let mut shell = Command::new("sh");
        shell
            .args(["-c", REMOVE_UNUSED_AGENTS])
            .env("HOME", home.path());
        feed(shell, &outdated_agents(&listing, &current))?;
        session.kill()?;
        session.wait()?;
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

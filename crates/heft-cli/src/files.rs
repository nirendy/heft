use super::operator::{parse_identity, text};
use super::output::emit;
use anyhow::{Context, Result, ensure};
use clap::Args;
use heft_core::action::{
    Action, ActionProgress, ActionReport, FileTarget, PlacementProblem, TransferMode,
};
use heft_core::format::format_bytes;
use heft_core::tree::FileIdentity;
use heft_scanner::{execute, preview};
use serde_json::{Value, json};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

static PROGRESS: ActionProgress = ActionProgress::new();

#[derive(Args, Debug)]
struct Approval {
    #[arg(long, help = "Do it, instead of showing what would happen")]
    apply: bool,
    #[arg(
        long,
        requires = "apply",
        value_name = "TOKEN",
        help = "Identity from the preview; repeat it once per PATH, in the same order"
    )]
    identity: Vec<String>,
}

#[derive(Args, Debug)]
pub(super) struct Rename {
    path: PathBuf,
    name: String,
    #[command(flatten)]
    approval: Approval,
}

#[derive(Args, Debug)]
pub(super) struct NewFolder {
    path: PathBuf,
    #[arg(
        long,
        help = "Create it, instead of only checking that it can be created"
    )]
    apply: bool,
}

#[derive(Args, Debug)]
pub(super) struct Transfer {
    #[arg(required = true, value_name = "PATH")]
    paths: Vec<PathBuf>,
    #[arg(long, value_name = "FOLDER", help = "Existing folder to put them in")]
    to: PathBuf,
    #[command(flatten)]
    approval: Approval,
}

impl Rename {
    pub(super) fn run(self, json: bool) -> Result<()> {
        let [target] = <[_; 1]>::try_from(self.approval.targets(&[self.path])?)
            .ok()
            .context("Expected one item")?;
        let name = self.name;
        run(Action::Rename { target, name }, self.approval.apply, json)
    }
}

impl NewFolder {
    pub(super) fn run(self, json: bool) -> Result<()> {
        let path = real_path(&self.path)?;
        let folder = path.parent().context("Missing folder")?;
        let name = path.file_name().context("Missing name")?;
        let action = Action::CreateFolder {
            folder: text(folder)?.to_owned(),
            name: text(Path::new(name))?.to_owned(),
        };
        run(action, self.apply, json)
    }
}

impl Transfer {
    pub(super) fn run(self, mode: TransferMode, json: bool) -> Result<()> {
        let folder = self
            .to
            .canonicalize()
            .with_context(|| format!("cannot open {}", self.to.display()))?;
        let action = Action::Transfer {
            targets: self.approval.targets(&self.paths)?,
            folder: text(&folder)?.to_owned(),
            mode,
        };
        run(action, self.approval.apply, json)
    }
}

impl Approval {
    fn targets(&self, paths: &[PathBuf]) -> Result<Vec<FileTarget>> {
        ensure!(
            !self.apply || self.identity.len() == paths.len(),
            "Give one --identity from the preview for each path"
        );
        let mut approved = self.identity.iter();
        let target = |path: &PathBuf| {
            let path = real_path(path)?;
            let identity = match approved.next() {
                Some(token) => parse_identity(Some(token))?,
                None => FileIdentity::observe_or_link(&path.symlink_metadata()?)
                    .context("Not a file, folder or link")?,
            };
            Ok(FileTarget {
                path: text(&path)?.to_owned(),
                identity,
            })
        };
        paths.iter().map(target).collect()
    }
}

fn real_path(path: &Path) -> Result<PathBuf> {
    let name = path
        .file_name()
        .with_context(|| format!("name the item itself, not {}", path.display()))?;
    let folder = path
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty());
    let folder = folder
        .unwrap_or(Path::new("."))
        .canonicalize()
        .with_context(|| format!("cannot open the folder of {}", path.display()))?;
    Ok(folder.join(name))
}

fn run(action: Action, apply: bool, json: bool) -> Result<()> {
    let identities: Vec<_> = match &action {
        Action::Rename { target, .. } => vec![target.clone()],
        Action::Transfer { targets, .. } => targets.clone(),
        _ => Vec::new(),
    };
    let outcome = if apply {
        execute_with_progress(action)
    } else {
        preview(&action)
    };
    let report = outcome.map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let ActionReport::Placed(report) = report else {
        anyhow::bail!("Unexpected result");
    };
    let items: Vec<_> = report
        .placed()
        .iter()
        .map(|item| {
            let from = item.from();
            let mut row = json!({"path": from, "to": item.to});
            let known = identities
                .iter()
                .find(|target| Some(target.path.as_str()) == from);
            if let Some(target) = known.filter(|_| !apply) {
                row["identity"] = json!(target.identity.to_string());
            }
            row
        })
        .collect();
    let problems: Vec<_> = report
        .failures()
        .iter()
        .map(|failed| json!({"path": failed.path, "problem": problem_text(&failed.problem)}))
        .collect();
    let has_items = !items.is_empty();
    let failed = problems.len();
    emit(
        &json!({
            "change": report.change(),
            "applied": apply,
            "items": items,
            "problems": problems,
            "cancelled": report.cancelled(),
        }),
        json,
    )?;
    ensure!(
        !report.cancelled(),
        "Cancelled; unfinished copies were removed"
    );
    ensure!(failed == 0, "{failed} not done; see problems");
    if !apply && !json && has_items {
        if identities.is_empty() {
            out!("help: add --apply to do this");
        } else {
            out!("help: add --apply, with --identity for each path, to do this");
        }
    }
    Ok(())
}

fn problem_text(problem: &PlacementProblem) -> Value {
    match problem {
        PlacementProblem::System(message) => json!(message),
        known => json!(known),
    }
}

fn execute_with_progress(action: Action) -> heft_core::action::ActionOutcome {
    #[cfg(unix)]
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        extern "C" fn cancel(_: libc::c_int) {
            PROGRESS.cancel();
        }
        let handler = cancel as extern "C" fn(libc::c_int);
        unsafe { libc::signal(signal, handler as libc::sighandler_t) };
    }
    std::thread::scope(|scope| {
        let (done, wait) = channel::<()>();
        if std::io::stderr().is_terminal() {
            scope.spawn(move || {
                let every = Duration::from_secs(1);
                while wait.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
                    let amount = PROGRESS.amount();
                    eprintln!(
                        "{} of {} · {} of {} files",
                        format_bytes(amount.bytes),
                        format_bytes(amount.total_bytes),
                        amount.files,
                        amount.total_files
                    );
                }
            });
        }
        let outcome = execute(action, &PROGRESS);
        drop(done);
        outcome
    })
}

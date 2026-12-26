#[cfg(feature = "agent-review")]
mod investigation;
#[cfg(feature = "agent-review")]
pub use investigation::{
    Investigation, Match, RuleEvidence, ToolBatch, ToolRule, agent_review_enabled,
};
pub use serve::HubServer;

macro_rules! out {
    ($($arg:tt)*) => { crate::write_line(format_args!($($arg)*)) };
}

use anyhow::Result;
use cli::run_clap_from;
use protocol::run_stdio;
use std::path::PathBuf;

mod archive;
mod cli;
mod operator;
mod output;
mod protocol;
mod serve;

fn write_line(line: std::fmt::Arguments<'_>) {
    use std::io::Write;
    if let Err(err) = writeln!(std::io::stdout().lock(), "{line}") {
        let closed_by_reader = err.kind() == std::io::ErrorKind::BrokenPipe;
        std::process::exit(i32::from(!closed_by_reader));
    }
}

pub fn report_error(err: &anyhow::Error) -> i32 {
    if let Some(usage) = err.downcast_ref::<clap::Error>() {
        eprint!("{usage}");
        return 2;
    }
    eprintln!("error: {err:#}");
    1
}

pub fn run_cli_main() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    let result = match try_run_cli_from_args(&args) {
        Some(result) => result,
        None if args.len() <= 1 => cli::home(),
        None => run_clap_from(&args),
    };
    result.map_or_else(|err| report_error(&err), |()| 0)
}

pub fn try_run_cli_from_args(args: &[String]) -> Option<Result<()>> {
    if args.len() <= 1 {
        return None;
    }

    if args[1] == "--agent" {
        let rest = &args[2..];
        return Some(match rest.first().map(String::as_str) {
            Some("version") | Some("--version") | Some("-V") => {
                out!("{}", heft_core::protocol::AGENT_VERSION);
                Ok(())
            }
            Some(_) => {
                let mut forwarded = vec![args[0].clone()];
                forwarded.extend(rest.iter().cloned());
                if forwarded[1] == "stdio" {
                    forwarded[1] = "--stdio".into();
                }
                run_clap_from(&forwarded)
            }
            None => Err(anyhow::anyhow!(
                "Missing --agent subcommand (expected --stdio or version)"
            )),
        });
    }

    match args[1].as_str() {
        a if a.starts_with("--hub=") => Some(run_clap_from(args)),
        "serve" | "drift" | "history" | "--hub" | "--json" => Some(run_clap_from(args)),
        "--stdio" | "status" | "scan" | "review" | "tag" | "dupes" | "lenses" | "snapshot"
        | "changes" | "help" | "--help" | "-h" | "--version" | "-V" => Some(run_clap_from(args)),
        _ => None,
    }
}

fn expand_remote_tilde(raw: &str) -> PathBuf {
    if raw == "~"
        && let Some(h) = dirs::home_dir()
    {
        return h;
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(h) = dirs::home_dir()
    {
        return h.join(rest);
    }
    PathBuf::from(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cli_dispatch_recognizes_headless_and_gui_args() {
        let tmp = tempfile::tempdir().unwrap();
        let store_arg = tmp.path().to_string_lossy().into_owned();
        assert!(try_run_cli_from_args(&["heft".into()]).is_none());
        assert!(try_run_cli_from_args(&["heft".into(), "/Users/example/repos".into()]).is_none());
        assert!(
            try_run_cli_from_args(&["heft".into(), "--agent".into(), "version".into()]).is_some()
        );
        assert!(try_run_cli_from_args(&["heft".into(), "lenses".into()]).is_some());
        assert!(
            try_run_cli_from_args(&[
                "heft".into(),
                "snapshot".into(),
                "--store-dir".into(),
                store_arg,
                "list".into(),
            ])
            .unwrap()
            .is_ok()
        );
        assert!(
            try_run_cli_from_args(&["heft".into(), "changes".into(), "../bad".into()])
                .unwrap()
                .is_err()
        );
    }
}

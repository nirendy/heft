use anyhow::Result;
use cli::run_clap_from;
use protocol::run_stdio;
use std::path::PathBuf;

mod cli;
mod operator;
mod protocol;

pub fn run_cli_main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(res) = try_run_cli_from_args(&args) {
        return res;
    }
    eprintln!(
        "Usage: heft-agent [--agent] (--stdio | version | status | scan <path> | dupes <path> | review | tag | lenses | snapshot ... | changes <from> [to])"
    );
    std::process::exit(2);
}

pub fn try_run_cli_from_args(args: &[String]) -> Option<Result<()>> {
    if args.len() <= 1 {
        return None;
    }

    if args[1] == "--agent" {
        let rest = &args[2..];
        return Some(match rest.first().map(String::as_str) {
            Some("version") | Some("--version") | Some("-V") => {
                println!("{}", heft_core::protocol::AGENT_VERSION);
                Ok(())
            }
            Some("build-profile") => {
                println!(
                    "{}",
                    if cfg!(debug_assertions) {
                        "debug"
                    } else {
                        "release"
                    }
                );
                Ok(())
            }
            Some("--stdio") | Some("stdio") => run_stdio(),
            Some(_) => {
                let mut forwarded = vec![args[0].clone()];
                forwarded.extend(rest.iter().cloned());
                run_clap_from(&forwarded)
            }
            None => Err(anyhow::anyhow!(
                "Missing --agent subcommand (expected --stdio or version)"
            )),
        });
    }

    match args[1].as_str() {
        "--stdio" | "status" | "scan" | "review" | "tag" | "dupes" | "lenses" | "snapshot"
        | "changes" | "--help" | "-h" | "--version" | "-V" => Some(run_clap_from(args)),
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

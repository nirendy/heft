use heft_core::listing::ListTarget;
use heft_core::protocol::{AgentEvent, AgentRequest, PROTOCOL_VERSION};
use heft_core::resources::TelemetryDetail::{Full, Summary};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn invalid_roots_terminate_once_and_the_session_remains_usable() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, b"test").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_heft-agent"))
        .args(["--agent", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for path in [dir.path().join("missing"), file, dir.path().to_path_buf()] {
        let request = AgentRequest::ScanDisk {
            path: path.to_str().unwrap().into(),
            max_depth: 1,
            include_hidden: true,
        };
        serde_json::to_writer(&mut stdin, &request).unwrap();
        writeln!(stdin).unwrap();
    }
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(15);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("agent did not finish");
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let events: Vec<_> = output
        .stdout
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice::<AgentEvent>(line).unwrap())
        .filter(|event| !matches!(event, AgentEvent::ScanProgress { .. }))
        .collect();
    assert!(matches!(
        events.as_slice(),
        [
            AgentEvent::Error { .. },
            AgentEvent::Error { .. },
            AgentEvent::ScanComplete { .. }
        ]
    ));
}

fn agent(timeout: &str) -> Child {
    Command::new(env!("CARGO_BIN_EXE_heft-agent"))
        .args(["--agent", "--stdio", "--idle-timeout-secs", timeout])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn assert_clean_exit_with_stdin_open(mut child: Child, minimum: Duration) {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert_eq!(status.code(), Some(0));
            assert!(start.elapsed() >= minimum);
            return;
        }
        if start.elapsed() > Duration::from_secs(8) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("agent failed to exit");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn persistent_stdio_and_eof() {
    let mut child = agent("2");
    let pid = child.id();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut exchange = |request: &str| {
        writeln!(input, "{request}").unwrap();
        let line = lines.next().unwrap().unwrap();
        assert!(child.try_wait().unwrap().is_none());
        assert_eq!(child.id(), pid);
        serde_json::from_str::<AgentEvent>(&line).unwrap()
    };
    assert!(matches!(
        exchange(r#"{"type":"Hello"}"#),
        AgentEvent::HelloAck {
            version: PROTOCOL_VERSION,
            ..
        }
    ));
    for (index, detail) in [Summary, Full, Summary, Full, Full].into_iter().enumerate() {
        let request = if index == 4 {
            r#"{"type":"Telemetry"}"#.to_owned()
        } else {
            serde_json::to_string(&AgentRequest::Telemetry { detail }).unwrap()
        };
        let AgentEvent::Telemetry { snapshot } = exchange(&request) else {
            panic!("expected telemetry")
        };
        if detail == Full {
            assert!(snapshot.processes.iter().any(|process| process.pid == pid));
        } else {
            assert!(snapshot.processes.is_empty());
        }
    }
    drop(input);
    assert_clean_exit_with_stdin_open(child, Duration::ZERO);
}

#[test]
fn idle_exit_with_stdin_still_open() {
    let mut child = agent("2");
    writeln!(child.stdin.as_mut().unwrap(), r#"{{"type":"Hello"}}"#).unwrap();
    let mut response = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut response)
        .unwrap();
    assert!(response.contains("HelloAck"));
    assert_clean_exit_with_stdin_open(child, Duration::from_millis(1800));
}

#[test]
fn disabled_timeout_still_exits_on_eof() {
    let mut child = agent("0");
    let mut input = child.stdin.take().unwrap();
    writeln!(input, r#"{{"type":"Hello"}}"#).unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert!(lines.next().unwrap().unwrap().contains("HelloAck"));
    std::thread::sleep(Duration::from_millis(250));
    assert!(child.try_wait().unwrap().is_none());
    drop(input);
    assert_clean_exit_with_stdin_open(child, Duration::ZERO);
}

#[test]
fn agent_refuses_to_remove_files_for_another_host() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().canonicalize().unwrap().join("keep");
    std::fs::write(&file, b"keep").unwrap();
    let identity = heft_core::tree::FileIdentity::observe(&file.metadata().unwrap()).unwrap();
    let mut child = agent("180");
    for mode in [
        heft_core::action::RemovalMode::Trash,
        heft_core::action::RemovalMode::Permanent,
    ] {
        let request = AgentRequest::Execute {
            action: heft_core::action::Action::Remove {
                targets: vec![heft_core::action::FileTarget {
                    path: file.to_str().unwrap().into(),
                    identity,
                }],
                mode,
            },
        };
        let line = serde_json::to_string(&request).unwrap();
        writeln!(child.stdin.as_mut().unwrap(), "{line}").unwrap();
    }
    let output = child.wait_with_output().unwrap();
    let replies = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        replies.matches("remote_removal_disabled").count(),
        2,
        "{replies}"
    );
    assert!(file.exists());
}

#[test]
fn agent_lists_a_folder_for_a_session_that_stays_open() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("one"), b"1").unwrap();
    let mut child = agent("180");
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    for expected in [1, 2] {
        let target = ListTarget::Folder(dir.path().to_str().unwrap().into());
        let request = serde_json::to_string(&AgentRequest::List { target }).unwrap();
        writeln!(input, "{request}").unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let AgentEvent::Listed { outcome } = serde_json::from_str(&line).unwrap() else {
            panic!("{line}");
        };
        assert_eq!(outcome.unwrap().len(), expected);
        std::fs::write(dir.path().join("two"), b"2").unwrap();
    }
    drop(input);
    assert!(child.wait().unwrap().success());
}

fn ask_to_copy(child: &mut Child, from: &std::path::Path, into: &std::path::Path) {
    let meta = from.symlink_metadata().unwrap();
    let action = heft_core::action::Action::Transfer {
        targets: vec![heft_core::action::FileTarget {
            path: from.to_str().unwrap().into(),
            identity: heft_core::tree::FileIdentity::observe(&meta).unwrap(),
        }],
        folder: into.to_str().unwrap().into(),
        mode: heft_core::action::TransferMode::Copy,
    };
    let line = serde_json::to_string(&AgentRequest::Execute { action }).unwrap();
    writeln!(child.stdin.as_mut().unwrap(), "{line}").unwrap();
}

#[test]
fn agent_copies_for_another_host_and_stops_when_its_input_closes() {
    const FILES: usize = 20_000;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (from, into) = (root.join("from"), root.join("into"));
    std::fs::create_dir(&from).unwrap();
    std::fs::create_dir(&into).unwrap();
    std::fs::write(root.join("note"), b"note").unwrap();
    for index in 0..FILES {
        std::fs::write(from.join(index.to_string()), b"data").unwrap();
    }
    let mut child = agent("180");
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut result = || loop {
        let mut line = String::new();
        assert!(output.read_line(&mut line).unwrap() > 0);
        match serde_json::from_str(&line).unwrap() {
            AgentEvent::ActionProgress { .. } => {}
            AgentEvent::ActionResult {
                outcome:
                    Ok(heft_core::action::ActionReport::Placed {
                        placed, cancelled, ..
                    }),
            } => return (placed.len(), cancelled),
            other => panic!("{other:?}"),
        }
    };
    ask_to_copy(&mut child, &root.join("note"), &into);
    assert_eq!(result(), (1, false));
    assert_eq!(std::fs::read(into.join("note")).unwrap(), b"note");

    ask_to_copy(&mut child, &from, &into);
    while std::fs::read_dir(&into).unwrap().count() < 2 {
        std::thread::yield_now();
    }
    drop(child.stdin.take());
    assert_eq!(result(), (0, true));
    assert!(child.wait().unwrap().success());
    assert_eq!(std::fs::read_dir(&into).unwrap().count(), 1);
    assert_eq!(std::fs::read_dir(&from).unwrap().count(), FILES);
}

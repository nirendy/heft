use heft_core::protocol::{AgentEvent, AgentRequest};
use std::{
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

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

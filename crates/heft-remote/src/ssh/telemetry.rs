use super::*;
use heft_core::protocol::PROTOCOL_VERSION;
use std::io::ErrorKind;
use std::process::{Child, ChildStdout};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::time::Duration;

type Reply = Result<(TelemetrySnapshot, bool)>;

// The owning worker is the only reader/writer. A zero-capacity channel
// serializes callers, including fallback probes, without buffering polls.
pub(crate) struct TelemetrySession(SyncSender<(TelemetryDetail, mpsc::Sender<Reply>)>);

impl TelemetrySession {
    pub(crate) fn start(endpoint: SshEndpoint) -> Self {
        let lookup = select_agent(AgentUse::Inspect);
        let mut command = endpoint.base_ssh_command();
        command.arg(format!(
            r#"{lookup}
[ -n "$agent" ] || exit 127
exec "$agent" --agent --stdio --idle-timeout-secs 180"#
        ));
        Self::with_command(endpoint, command, Duration::from_secs(120))
    }

    fn with_command(endpoint: SshEndpoint, mut command: Command, idle: Duration) -> Self {
        let (tx, rx) = mpsc::sync_channel::<(TelemetryDetail, mpsc::Sender<Reply>)>(0);
        std::thread::spawn(move || {
            let mut session = None;
            loop {
                let request = match rx.recv_timeout(idle) {
                    Ok(request) => request,
                    Err(RecvTimeoutError::Timeout) => {
                        session = None;
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                let (detail, reply) = request;
                let _ = reply.send(endpoint.poll_telemetry(&mut command, &mut session, detail));
            }
        });
        Self(tx)
    }

    pub(crate) fn poll(&self, detail: TelemetryDetail) -> Reply {
        let (tx, rx) = mpsc::channel();
        self.0
            .send((detail, tx))
            .map_err(|_| anyhow::anyhow!("Telemetry worker stopped"))?;
        rx.recv()?
    }
}

struct Session {
    child: Child,
    output: BufReader<ChildStdout>,
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

impl Session {
    fn connect(command: &mut Command) -> Result<Option<Self>> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Failed to launch ssh")?;
        let output = BufReader::new(child.stdout.take().expect("piped stdout"));
        let mut session = Self { child, output };
        match session.exchange(&AgentRequest::Hello) {
            Ok(AgentEvent::HelloAck {
                version: PROTOCOL_VERSION,
                ..
            }) => Ok(Some(session)),
            Ok(AgentEvent::HelloAck { version, .. }) => {
                bail!("Unsupported agent protocol {version}")
            }
            Ok(_) => bail!("Expected HelloAck from remote agent"),
            Err(err) => {
                drop(session.child.stdin.take());
                let status = session.child.wait()?;
                if status.code() == Some(127) {
                    return Ok(None);
                }
                Err(err.context(format!("SSH handshake failed ({status})")))
            }
        }
    }

    fn exchange(&mut self, request: &AgentRequest) -> Result<AgentEvent> {
        let stdin = self.child.stdin.as_mut().expect("piped stdin");
        writeln!(stdin, "{}", serde_json::to_string(request)?)?;
        let mut line = String::new();
        loop {
            line.clear();
            if self.output.read_line(&mut line)? == 0 || !line.ends_with('\n') {
                return Err(std::io::Error::from(ErrorKind::UnexpectedEof).into());
            }
            if !line.trim().is_empty() {
                return Ok(serde_json::from_str(&line)?);
            }
        }
    }
}

fn request(
    command: &mut Command,
    session: &mut Option<Session>,
    detail: TelemetryDetail,
) -> Result<Option<AgentEvent>> {
    let mut retried = false;
    loop {
        let result = (|| {
            if session.is_none() {
                *session = Session::connect(command)?;
            }
            session
                .as_mut()
                .map(|s| s.exchange(&AgentRequest::Telemetry { detail }))
                .transpose()
        })();
        match result {
            Ok(event) => return Ok(event),
            Err(err) => {
                *session = None;
                if retried
                    || !err.downcast_ref::<std::io::Error>().is_some_and(|e| {
                        matches!(
                            e.kind(),
                            ErrorKind::BrokenPipe
                                | ErrorKind::UnexpectedEof
                                | ErrorKind::ConnectionReset
                        )
                    })
                {
                    return Err(err);
                }
                retried = true;
            }
        }
    }
}

impl SshEndpoint {
    fn poll_telemetry(
        &self,
        command: &mut Command,
        session: &mut Option<Session>,
        detail: TelemetryDetail,
    ) -> Result<(TelemetrySnapshot, bool)> {
        if let Some(evt) = request(command, session, detail)? {
            match evt {
                AgentEvent::Telemetry { mut snapshot } => {
                    if detail == TelemetryDetail::Summary {
                        snapshot.processes.clear();
                    }
                    let cores = &snapshot.cpu.per_core_pct;
                    if !cores.is_empty() && cores.len() == snapshot.host.core_count {
                        snapshot.cpu.total_pct = cores.iter().sum::<f32>() / cores.len() as f32;
                    }
                    snapshot.host.id.clone_from(&self.id);
                    snapshot.host.label.clone_from(&self.label);
                    snapshot.host.is_remote = true;
                    return Ok((snapshot, true));
                }
                AgentEvent::Error { message } => bail!("{message}"),
                _ => bail!("Expected telemetry response"),
            }
        }
        let snap = self.telemetry_posix_fallback(detail)?;
        Ok((snap, false))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn reconnects_once_then_reuses_and_reaps_the_session() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let endpoint = SshEndpoint {
            id: HostId::ssh("fixture"),
            label: "Fixture".into(),
            target: "fixture".into(),
            user: None,
            port: None,
            identity_file: None,
        };
        let snapshot = parse_posix_telemetry(&endpoint.id, &endpoint.label, "");
        let mut cmd = Command::new("sh");
        cmd.current_dir(dir.path())
            .env(
                "ACK",
                serde_json::to_string(&AgentEvent::HelloAck {
                    version: PROTOCOL_VERSION,
                    host: snapshot.host.clone(),
                })?,
            )
            .env(
                "SAMPLE",
                serde_json::to_string(&AgentEvent::Telemetry { snapshot })?,
            )
            .arg("-c")
            .arg(
                r#"
                read -r hello || exit 1
                echo "$hello" >> starts
                printf '%s\n' "$ACK"
                while read -r request; do
                    if [ ! -f failed ]; then touch failed; exit 1; fi
                    printf '%s\n' "$SAMPLE"
                done
                touch closed
            "#,
            );
        let session = TelemetrySession::with_command(endpoint, cmd, Duration::from_millis(500));
        std::thread::scope(|scope| {
            for _ in 0..5 {
                scope.spawn(|| assert!(session.poll(TelemetryDetail::Summary).unwrap().1));
            }
        });
        let starts = std::fs::read_to_string(dir.path().join("starts"))?;
        assert_eq!(starts.lines().count(), 2);
        assert!(starts.lines().all(|s| s.contains("Hello")));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !dir.path().join("closed").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "idle stdin stayed open"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }
}

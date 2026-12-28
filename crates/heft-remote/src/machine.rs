use crate::ssh::AgentSession;
use anyhow::{Result, bail};
use heft_core::HostId;
use heft_core::protocol::{AgentEvent, AgentRequest};
use heft_core::resources::{TelemetryDetail, TelemetrySnapshot};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const SHARED_READING_AGE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct MachineIdentity(pub(crate) String);

#[derive(Default, Clone)]
pub struct Machines(Arc<Mutex<HashMap<MachineIdentity, Weak<Machine>>>>);

impl Machines {
    pub(crate) fn identified_as(&self, identity: Option<MachineIdentity>) -> Arc<Machine> {
        let machine = Arc::<Machine>::default();
        let Some(identity) = identity else {
            return machine;
        };
        let mut known = self.0.lock();
        known.retain(|_, machine| machine.strong_count() > 0);
        if let Some(machine) = known.get(&identity).and_then(Weak::upgrade) {
            return machine;
        }
        known.insert(identity, Arc::downgrade(&machine));
        machine
    }
}

#[derive(Default)]
pub(crate) struct Machine(Mutex<Telemetry>);

#[derive(Default)]
struct Telemetry {
    connection: Option<Connection>,
    latest: Option<Latest>,
}

struct Connection {
    opened_by: HostId,
    session: AgentSession,
}

struct Latest {
    asked_by: HostId,
    detail: TelemetryDetail,
    at: Instant,
    snapshot: TelemetrySnapshot,
}

impl Latest {
    fn answers(&self, host: &HostId, detail: TelemetryDetail) -> bool {
        self.asked_by != *host
            && (self.detail == detail || self.detail == TelemetryDetail::Full)
            && self.at.elapsed() < SHARED_READING_AGE
    }
}

impl Machine {
    pub(crate) fn read(
        &self,
        host: &HostId,
        detail: TelemetryDetail,
        open: impl Fn() -> AgentSession,
    ) -> Result<Option<TelemetrySnapshot>> {
        let mut telemetry = self.0.lock();
        if let Some(latest) = &telemetry.latest
            && latest.answers(host, detail)
        {
            return Ok(Some(latest.snapshot.clone()));
        }
        match telemetry.ask(host, detail, open)? {
            None => Ok(None),
            Some(AgentEvent::Telemetry { snapshot }) => {
                telemetry.latest = Some(Latest {
                    asked_by: host.clone(),
                    detail,
                    at: Instant::now(),
                    snapshot: (*snapshot).clone(),
                });
                Ok(Some(*snapshot))
            }
            Some(AgentEvent::Error { message }) => bail!("{message}"),
            Some(_) => bail!("Expected telemetry response"),
        }
    }

    pub(crate) fn reconnect(&self) {
        self.0.lock().connection = None;
    }
}

impl Telemetry {
    fn ask(
        &mut self,
        host: &HostId,
        detail: TelemetryDetail,
        open: impl Fn() -> AgentSession,
    ) -> Result<Option<AgentEvent>> {
        loop {
            let connection = self.connection.get_or_insert_with(|| Connection {
                opened_by: host.clone(),
                session: open(),
            });
            match connection.session.ask(AgentRequest::Telemetry { detail }) {
                Ok(event) => return Ok(event),
                Err(error) => {
                    let own = connection.opened_by == *host;
                    self.connection = None;
                    if own {
                        return Err(error);
                    }
                }
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use heft_core::protocol::PROTOCOL_VERSION;
    use std::path::Path;
    use std::process::Command;

    fn agent(folder: &Path, reached_as: &str) -> AgentSession {
        let event = |event| serde_json::to_string(&event).unwrap();
        let snapshot = TelemetrySnapshot::default();
        let mut command = Command::new("sh");
        command
            .current_dir(folder)
            .env("NAME", reached_as)
            .env(
                "ACK",
                event(AgentEvent::HelloAck {
                    version: PROTOCOL_VERSION,
                    host: snapshot.host.clone(),
                }),
            )
            .env(
                "SAMPLE",
                event(AgentEvent::Telemetry {
                    snapshot: Box::new(snapshot),
                }),
            )
            .args([
                "-c",
                r#"[ ! -f "$NAME-is-down" ] || exit 1
                read -r hello
                echo "$NAME" >> started
                printf '%s\n' "$ACK"
                while read -r request; do
                    [ ! -f "$NAME-is-down" ] || exit 1
                    echo "$NAME" >> readings
                    printf '%s\n' "$SAMPLE"
                done"#,
            ]);
        AgentSession::with_command(command, Duration::from_secs(60))
    }

    #[test]
    fn two_names_for_one_machine_share_an_agent_until_its_route_fails() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let lines = |file: &str| -> Vec<String> {
            let text = std::fs::read_to_string(folder.path().join(file)).unwrap_or_default();
            text.lines().map(str::to_owned).collect()
        };
        let machines = Machines::default();
        let identity = |id: &str| Some(MachineIdentity(id.into()));
        let by_address = machines.identified_as(identity("same"));
        let by_name = machines.identified_as(identity("same"));
        assert!(!Arc::ptr_eq(
            &by_name,
            &machines.identified_as(identity("other"))
        ));
        assert!(!Arc::ptr_eq(
            &machines.identified_as(None),
            &machines.identified_as(None)
        ));
        let read = |machine: &Machine, name: &str| {
            machine.read(&HostId::ssh(name), TelemetryDetail::Full, || {
                agent(folder.path(), name)
            })
        };

        assert!(read(&by_address, "address")?.is_some());
        assert!(read(&by_name, "name")?.is_some());
        assert_eq!(lines("started"), ["address"]);
        assert_eq!(lines("readings"), ["address"]);

        std::fs::write(folder.path().join("address-is-down"), "")?;
        std::thread::sleep(SHARED_READING_AGE);
        assert!(read(&by_name, "name")?.is_some());
        assert_eq!(lines("started"), ["address", "name"]);
        Ok(())
    }
}

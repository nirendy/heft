mod workspace;
use chrono::{DateTime, Utc};
use heft_ui::{ThemeKind, apply_theme, configure_fonts, theme_for, tr};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, BufRead, Read, Write},
    sync::mpsc::{self, Receiver, TryRecvError},
};
use workspace::Workspace;

pub(super) fn run(launch: crate::Launch, extra_args: bool) -> eframe::Result<()> {
    if extra_args || !heft_config::review::enabled() {
        eprintln!(
            "{}",
            if extra_args {
                tr!(agent_usage)
            } else {
                tr!(agent_disabled)
            }
        );
        std::process::exit(2);
    }
    eframe::run_native(
        "Heft",
        crate::options(launch.icon),
        Box::new(move |cc| Ok(Box::new(Follow::new(&cc.egui_ctx, launch.menu_bar)))),
    )
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Process {
    pid: u32,
    name: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    id: u32,
    target: String,
    change: String,
    why: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Inspection {
    machine: String,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    processes: Vec<Process>,
    proposal: Option<Proposal>,
}

fn readable(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 512
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentMessage {
    reply: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Event {
    Message(AgentMessage),
    Inspection(Inspection),
    Report(Box<heft_application::review::Investigation>),
}

fn read_event(input: &mut impl BufRead) -> io::Result<Option<Event>> {
    let mut line = Vec::new();
    if input.take(1048577).read_until(b'\n', &mut line)? == 0 {
        return Ok(None);
    }
    if line.len() > 1048576 || !line.ends_with(b"\n") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let event: Event = serde_json::from_slice(&line)?;
    let Event::Inspection(view) = &event else {
        return Ok(Some(event));
    };
    if line.len() > 65536 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if !readable(&view.machine)
        || view.start > view.end
        || view.processes.is_empty()
        || !view.processes.iter().all(|p| readable(&p.name))
        || view
            .proposal
            .as_ref()
            .is_some_and(|p| !readable(&p.target) || !readable(&p.change) || !readable(&p.why))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(event))
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Decision {
    Approve,
    Decline,
}

#[derive(Serialize)]
struct Reply<'a> {
    decision: Decision,
    inspection: &'a Inspection,
}

#[derive(Default)]
struct Session {
    workspace: Workspace,
    current: Option<Inspection>,
    pending: Option<Inspection>,
    last: Option<(u32, Decision)>,
}

impl Session {
    fn inspect(&mut self, view: Inspection) -> io::Result<()> {
        if let Some(proposal) = &view.proposal {
            if self.pending.is_some() || proposal.id <= self.last.map_or(0, |(id, _)| id) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.pending = Some(view);
            self.current = None;
        } else {
            self.current = Some(view);
        }
        Ok(())
    }

    fn decide(&mut self, decision: Decision) -> io::Result<Vec<u8>> {
        let inspection = self.pending.take().ok_or(io::ErrorKind::InvalidInput)?;
        let proposal = inspection
            .proposal
            .as_ref()
            .ok_or(io::ErrorKind::InvalidInput)?;
        let mut reply = serde_json::to_vec(&Reply {
            decision,
            inspection: &inspection,
        })?;
        reply.push(b'\n');
        self.last = Some((proposal.id, decision));
        self.current.get_or_insert(inspection);
        Ok(reply)
    }
}

#[derive(Default)]
struct Follow {
    connection: Option<Connection>,
    last_check: Option<std::time::Instant>,
    menu_bar: Option<crate::AttachMenuBar>,
    minimized: bool,
    app: Option<Box<crate::HeftApp>>,
}

impl Follow {
    fn new(ctx: &egui::Context, menu_bar: Option<crate::AttachMenuBar>) -> Self {
        configure_fonts(ctx);
        apply_theme(ctx, &theme_for(ThemeKind::Obsidian));
        Self {
            menu_bar,
            ..Self::default()
        }
    }
}

impl eframe::App for Follow {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let interval = std::time::Duration::from_secs(1);
        if self.last_check.is_none_or(|t| t.elapsed() >= interval) {
            if !heft_config::review::enabled() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            self.last_check = Some(std::time::Instant::now());
        }
        ui.ctx().request_repaint_after(interval);
        if let Some(connection) = &mut self.connection {
            if connection.ended.is_none() {
                connection.ended = connection.poll(ui.ctx());
            }
            if self.minimized {
                let app = self.app.get_or_insert_with(|| {
                    Box::new(crate::HeftApp::new(ui.ctx(), None, self.menu_bar))
                });
                egui::Panel::top("review_dock")
                    .resizable(false)
                    .frame(
                        egui::Frame::new()
                            .fill(ui.visuals().window_fill)
                            .inner_margin(9),
                    )
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button(tr!(restore_review)).clicked() {
                                self.minimized = false;
                            }
                            ui.strong(connection.ended.unwrap_or(tr!(following_agent)));
                            ui.add(
                                egui::Label::new(connection.session.workspace.status()).truncate(),
                            );
                        });
                    });
                app.ui(ui, frame);
                return;
            }
        }
        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        egui::Frame::new()
            .fill(ui.visuals().window_fill)
            .inner_margin(24)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                ui.spacing_mut().item_spacing = egui::vec2(16.0, 9.0);
                ui.spacing_mut().button_padding = egui::vec2(12.0, 7.0);
                if let Some(connection) = &mut self.connection {
                    connection.show(ui, &mut self.minimized);
                } else {
                    ui.add_space(100.0);
                    ui.vertical_centered(|ui| {
                        ui.heading(tr!(agent_invitation));
                        ui.label(tr!(agent_notice));
                        if ui.button(tr!(start_following)).clicked() {
                            self.connection = Some(Connection::start(ui.ctx()));
                        }
                        if ui.button(tr!(cancel)).clicked() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                }
            });
    }
}

struct Connection {
    incoming: Receiver<io::Result<Event>>,
    session: Session,
    sending: Option<Receiver<io::Result<()>>>,
    ended: Option<&'static str>,
}

impl Connection {
    fn start(ctx: &egui::Context) -> Self {
        let ctx = ctx.clone();
        let (tx, incoming) = mpsc::sync_channel(8);
        std::thread::spawn(move || {
            let mut input = io::stdin().lock();
            while let Some(event) = read_event(&mut input).transpose() {
                let failed = event.is_err();
                if tx.send(event).is_err() {
                    return;
                }
                ctx.request_repaint();
                if failed {
                    break;
                }
            }
            drop(tx);
            ctx.request_repaint();
        });
        Self {
            incoming,
            session: Session::default(),
            sending: None,
            ended: None,
        }
    }

    fn poll(&mut self, ctx: &egui::Context) -> Option<&'static str> {
        if let Some(sending) = &self.sending {
            match sending.try_recv() {
                Ok(Ok(())) => self.sending = None,
                Err(TryRecvError::Empty) => return None,
                _ => return Some(tr!(agent_error)),
            }
        }
        for _ in 0..8 {
            match self.incoming.try_recv() {
                Ok(Ok(event)) => {
                    let result = match event {
                        Event::Message(msg) if readable(&msg.reply) => {
                            self.session.workspace.message = msg.reply;
                            Ok(())
                        }
                        Event::Inspection(view) if !self.session.workspace.active() => {
                            self.session.inspect(view)
                        }
                        Event::Report(report)
                            if self.session.pending.is_none() && self.session.current.is_none() =>
                        {
                            self.session.workspace.record(*report)
                        }
                        _ => return Some(tr!(agent_error)),
                    };
                    if result.is_err() {
                        return Some(tr!(agent_error));
                    }
                }
                Ok(_) => return Some(tr!(agent_error)),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => return Some(tr!(agent_ended)),
            }
        }
        ctx.request_repaint();
        None
    }
}

fn scope(ui: &mut egui::Ui, view: &Inspection) {
    ui.strong(tr!(agent_scope));
    ui.heading(&view.machine);
    ui.monospace(format!(
        "{}  →  {}",
        view.start.naive_utc(),
        view.end.naive_utc()
    ));
    ui.add_space(10.0);
    ui.strong(tr!(processes));
    for Process { pid, name } in &view.processes {
        ui.monospace(format!(tr!(agent_process_fmt), pid = pid, name = name));
    }
}

fn review(ui: &mut egui::Ui, view: &Inspection) -> Option<Decision> {
    let Proposal {
        id,
        target,
        change,
        why,
    } = view.proposal.as_ref()?;
    ui.heading(format!(tr!(agent_request_fmt), id = id));
    ui.separator();
    for (label, value) in [
        (tr!(agent_target), target),
        (tr!(agent_change), change),
        (tr!(agent_reason), why),
    ] {
        ui.strong(label);
        ui.label(value);
        ui.add_space(8.0);
    }
    scope(ui, view);
    ui.separator();
    ui.horizontal(|ui| {
        if ui.button(tr!(agent_decline)).clicked() {
            Some(Decision::Decline)
        } else if ui.button(tr!(agent_approve)).clicked() {
            Some(Decision::Approve)
        } else {
            None
        }
    })
    .inner
}

impl Connection {
    fn show(&mut self, ui: &mut egui::Ui, minimized: &mut bool) {
        let (title, close) = if self.ended.is_some() {
            (tr!(agent_finished), tr!(agent_close))
        } else {
            (tr!(following_agent), tr!(stop_following))
        };
        if ui
            .horizontal(|ui| {
                ui.heading(title);
                if ui.button(tr!(minimize_review)).clicked() {
                    *minimized = true;
                }
                ui.button(close).clicked()
            })
            .inner
        {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if let Some(message) = self.ended {
            ui.label(message);
        } else if !self.session.workspace.active() {
            ui.label(tr!(agent_notice));
        }
        ui.separator();
        if self.ended.is_some() {
            return;
        }
        if self.session.workspace.active() {
            if let Some(reply) = ui
                .add_enabled_ui(self.sending.is_none(), |ui| self.session.workspace.show(ui))
                .inner
            {
                self.send(ui.ctx().clone(), reply);
            }
            return;
        }
        if let Some((id, decision)) = self.session.last {
            ui.label(match decision {
                Decision::Approve => format!(tr!(agent_approved_fmt), id = id),
                Decision::Decline => format!(tr!(agent_declined_fmt), id = id),
            });
        }
        ui.columns(2, |columns| {
            egui::ScrollArea::vertical()
                .id_salt("inspection")
                .show(&mut columns[0], |ui| {
                    ui.heading(tr!(agent_live));
                    ui.separator();
                    if let Some(view) = self
                        .session
                        .current
                        .as_ref()
                        .or(self.session.pending.as_ref())
                    {
                        scope(ui, view);
                    } else {
                        ui.label(tr!(agent_waiting));
                    }
                });
            let Some(view) = &self.session.pending else {
                columns[1].weak(tr!(agent_no_proposal));
                return;
            };
            let result = egui::ScrollArea::vertical()
                .id_salt(("proposal", view.proposal.as_ref().map(|p| p.id)))
                .show(&mut columns[1], |ui| review(ui, view));
            if let Some(decision) = result.inner {
                self.respond(columns[1].ctx().clone(), decision);
            }
        });
    }

    fn respond(&mut self, ctx: egui::Context, decision: Decision) {
        let Ok(reply) = self.session.decide(decision) else {
            self.ended = Some(tr!(agent_error));
            return;
        };
        self.send(ctx, reply);
    }

    fn send(&mut self, ctx: egui::Context, reply: Vec<u8>) {
        if !heft_config::review::enabled() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.sending = Some(rx);
        std::thread::spawn(move || {
            let mut out = io::stdout().lock();
            let _ = tx.send(out.write_all(&reply).and_then(|()| out.flush()));
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn sample() -> Value {
        json!({
            "machine":"demo", "start":"2026-12-25T12:00:00Z", "end":"2026-12-25T12:05:00Z",
            "processes":[{"pid":42,"name":"worker"}],
            "proposal":{"id":1,"target":"worker","change":"Relabel","why":"Testing"}
        })
    }

    fn parse(value: &Value) -> io::Result<Inspection> {
        match read_event(&mut format!("{value}\n").as_bytes())? {
            Some(Event::Inspection(v)) => Ok(v),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    #[test]
    fn following_does_not_grant_permission_or_redirect_a_decision() {
        let mut session = Session::default();
        let mut focus = sample();
        focus["machine"] = json!("other");
        focus["proposal"] = Value::Null;
        session.inspect(parse(&focus).unwrap()).unwrap();
        assert!(session.decide(Decision::Approve).is_err());
        session.inspect(parse(&sample()).unwrap()).unwrap();
        session.inspect(parse(&focus).unwrap()).unwrap();
        assert_eq!(session.current.as_ref().unwrap().machine, "other");
        let replies = session.decide(Decision::Approve).unwrap();
        assert!(session.decide(Decision::Approve).is_err());
        assert_eq!(
            serde_json::from_slice::<Value>(&replies).unwrap(),
            json!({"decision":"approve","inspection":sample()})
        );
        assert!(session.inspect(parse(&sample()).unwrap()).is_err());
    }

    #[test]
    fn cannot_replace_a_pending_change_or_reuse_a_decline() {
        let mut session = Session::default();
        let mut second = sample();
        second["proposal"]["id"] = json!(2);
        session.inspect(parse(&sample()).unwrap()).unwrap();
        assert!(session.inspect(parse(&second).unwrap()).is_err());
        let replies = session.decide(Decision::Decline).unwrap();
        session.inspect(parse(&second).unwrap()).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&replies).unwrap(),
            json!({"decision":"decline","inspection":sample()})
        );
        assert!(session.pending.is_some());
    }

    #[test]
    fn agent_reply_cannot_approve_a_pending_change() {
        let (tx, incoming) = mpsc::sync_channel(2);
        tx.send(parse(&sample()).map(Event::Inspection))
            .ok()
            .unwrap();
        let message = read_event(&mut &b"{\"reply\":\"approved\"}\n"[..])
            .unwrap()
            .unwrap();
        tx.send(Ok(message)).ok().unwrap();
        let mut connection = Connection {
            incoming,
            session: Session::default(),
            sending: None,
            ended: None,
        };
        assert!(connection.poll(&egui::Context::default()).is_none());
        assert_eq!(connection.session.workspace.status(), "approved");
        assert!(connection.session.pending.is_some());
        assert!(connection.sending.is_none());
        assert!(connection.session.last.is_none());
    }

    #[test]
    fn disconnect_ends_review_without_a_decision() {
        let (tx, incoming) = mpsc::sync_channel(1);
        tx.send(parse(&sample()).map(Event::Inspection))
            .ok()
            .unwrap();
        let mut connection = Connection {
            incoming,
            session: Session::default(),
            sending: None,
            ended: None,
        };
        let ctx = egui::Context::default();
        assert!(connection.poll(&ctx).is_none());
        assert!(connection.session.pending.is_some());
        drop(tx);
        assert_eq!(connection.poll(&ctx), Some(tr!(agent_ended)));
        assert!(connection.sending.is_none());
        assert!(connection.session.last.is_none());
    }

    #[test]
    fn incomplete_ambiguous_or_oversized_input_fails_closed() {
        for (path, value) in [
            ("/start", json!("2026-12-26T12:00:00Z")),
            ("/machine", json!(" ")),
            ("/processes", json!([])),
            ("/proposal/target", json!("a\nb")),
            ("/proposal/why", json!("")),
        ] {
            let mut bad = sample();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(parse(&bad).is_err());
        }
        let mut injected = sample();
        injected["approved"] = json!(true);
        assert!(parse(&injected).is_err());
        assert!(read_event(&mut sample().to_string().as_bytes()).is_err());
        assert!(read_event(&mut &vec![b'x'; 1048577][..]).is_err());
    }
}

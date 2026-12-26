use super::super::operator::rules;
use super::super::output::emit;
use super::CliResource;
use anyhow::{Context, Result, ensure};
use clap::Args;
use heft_application::explain::{
    Answer, Candidate, Explanation, Question, Subject, explain, lenses_on,
};
use heft_core::format::{collapse_home, format_bytes, format_pct};
use heft_core::resources::{ProcessInfo, TelemetryDetail};
use heft_core::{HostId, Resource};
use heft_lenses::{
    Evidence, LensEngine, LensExplainRow, PassedOver, Reach, RuleKind, RuleMatch,
    default_lens_config_path,
};
use heft_remote::{
    HostTransport, HubClient, build_transport, default_hosts_path, load_hosts_with_discovery,
};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Args, Debug)]
pub(crate) struct Explain {
    #[arg(help = "A path, a PID, or the name of a running program")]
    target: String,
    #[arg(
        long,
        value_name = "DIM",
        help = "Explain only this lens, and the one it follows"
    )]
    dimension: Option<String>,
    #[arg(long, value_enum, help = "What the process uses [default: cpu]")]
    resource: Option<CliResource>,
    #[arg(
        long,
        help = "Explain it on another host, with the rules saved on this machine"
    )]
    host: Option<String>,
    #[arg(
        long,
        value_name = "ID",
        help = "Measure how many files a correction would cover in this saved scan"
    )]
    snapshot: Option<String>,
    #[arg(long, requires = "snapshot")]
    store_dir: Option<PathBuf>,
    #[arg(long, help = "Use this rules file")]
    config: Option<PathBuf>,
}

pub(crate) struct Reached {
    id: HostId,
    transport: Arc<dyn HostTransport>,
}

impl Reached {
    pub(crate) fn new(name: &str) -> Result<Self> {
        let is_local = name == HostId::LOCAL.as_str();
        let hosts = if is_local {
            vec![heft_remote::HostProfile::local()]
        } else {
            load_hosts_with_discovery(&default_hosts_path(), true)
        };
        let is_named = |host: &&heft_remote::HostProfile| {
            [host.id.as_str(), host.id.name(), &host.label].contains(&name)
        };
        let host = hosts.iter().find(is_named).with_context(|| {
            let known: Vec<&str> = hosts.iter().map(|host| host.id.name()).collect();
            format!("no host \"{name}\"; choose from {}", known.join(", "))
        })?;
        Ok(Self {
            id: host.id.clone(),
            transport: build_transport(host),
        })
    }

    pub(crate) fn lenses(&self, own: &LensEngine) -> Result<LensEngine> {
        lenses_on(own, &self.id, self.transport.as_ref())
            .with_context(|| format!("cannot read the home folder of {}", self.id))
    }

    pub(crate) fn processes(&self) -> Result<Vec<ProcessInfo>> {
        let report = self.transport.poll_telemetry(TelemetryDetail::Full)?;
        let mut processes = report.snapshot.processes;
        let own = (self.id == HostId::LOCAL).then(std::process::id);
        processes.retain(|process| Some(process.pid) != own);
        Ok(processes)
    }
}

impl Explain {
    fn resource(&self) -> Option<Resource> {
        self.resource.map(Resource::from)
    }

    pub(super) fn ask(&self, hub: &HubClient, json: bool) -> Result<()> {
        ensure!(
            self.config.is_none() && self.snapshot.is_none(),
            "--config and --snapshot are local only"
        );
        let mut params = vec![("target", self.target.as_str())];
        params.extend(self.dimension.as_deref().map(|name| ("dimension", name)));
        params.extend(self.resource().map(|r| ("resource", r.as_str())));
        let answer = hub.get("/v1/explain", self.host.as_deref(), &params)?;
        self.print(&answer, json)
    }

    pub(super) fn run(&self, json: bool) -> Result<()> {
        let file = self.config.clone().unwrap_or_else(default_lens_config_path);
        let own = rules(&file)?;
        let host = Reached::new(self.host.as_deref().unwrap_or("local"))?;
        let lenses = host.lenses(&own)?;
        let saved = match &self.snapshot {
            Some(id) => Some(super::open_store(self.store_dir.as_deref())?.load(id)?),
            None => None,
        };
        if let Some(saved) = &saved {
            ensure!(
                saved.meta.host_id == host.id,
                "Snapshot belongs to a different host"
            );
        }
        let question = Question {
            target: &self.target,
            resource: self.resource(),
            dimension: self.dimension.as_deref(),
        };
        let tree = saved.as_ref().and_then(|saved| saved.disk.as_ref());
        let answer = explain(&lenses, host.transport.as_ref(), question, tree)?;
        self.print(&answer, json)
    }

    fn print(&self, answer: &Answer, json: bool) -> Result<()> {
        if json {
            return emit(&serde_json::to_value(answer)?, json);
        }
        match answer {
            Answer::Explained(explained) => self.describe(explained),
            Answer::Choose(candidates) => self.choose(candidates),
        }
        Ok(())
    }

    fn choose(&self, candidates: &[Candidate]) {
        out!("{} processes are {}:", candidates.len(), self.target);
        for process in candidates.iter().take(MOST_LISTED) {
            out!(
                "  {:>7}  started by {:<7}  {:>7} CPU  {:>9}  in {}",
                process.pid,
                process.parent.map_or("-".into(), |pid| pid.to_string()),
                format_pct(process.cpu_pct),
                format_bytes(process.memory_bytes),
                process.cwd.as_deref().unwrap_or("-")
            );
        }
        if candidates.len() > MOST_LISTED {
            out!("  and {} more", candidates.len() - MOST_LISTED);
        }
        out!("help: heft explain <PID>");
    }

    fn describe(&self, explained: &Explanation) {
        let home = explained.home.as_str();
        let host = explained.host.name();
        match &explained.subject {
            Subject::Path(path) => out!("{} on {host}", collapse_home(path, home)),
            Subject::Process {
                pid,
                name,
                exe,
                cwd,
                parent,
            } => {
                let known = |path: &Option<String>| match path {
                    Some(path) => collapse_home(path, home),
                    None => "unknown".into(),
                };
                out!("{name} ({pid}) on {host} · {}", explained.resource.as_str());
                out!("  program {} · working folder {}", known(exe), known(cwd));
                if let Some(parent) = parent {
                    out!("  started by {parent}");
                }
            }
        }
        for row in &explained.lenses {
            describe_row(row, home);
            let same = |reach: &&Reach| reach.dimension == row.dimension;
            if let Some(reach) = explained.corrections.iter().find(same) {
                out!("  change {}", describe_reach(reach, home));
            }
            let offered = explained.parent_marks.iter();
            let offered = offered
                .filter(|offer| offer.dimension == row.dimension)
                .zip(&row.parent_mark);
            for (offer, parent) in offered {
                out!(
                    "  offer  {} ({}) started it and is {}; `heft lenses --from-parent \"{}\"` would count it there{}",
                    parent.name,
                    parent.pid,
                    parent.mark,
                    offer.dimension,
                    match offer.processes.len() {
                        0 => String::new(),
                        more => format!(", and mark {more} more processes"),
                    }
                );
            }
        }
        let is_path = matches!(explained.subject, Subject::Path(_));
        if is_path
            && explained
                .corrections
                .iter()
                .any(|reach| reach.files.is_none())
        {
            out!("help: add --snapshot ID to measure the files a rule would cover");
        }
    }
}

const MOST_LISTED: usize = 20;
const MOST_NAMES: usize = 5;

fn describe_row(row: &LensExplainRow, home: &str) {
    let mark = row.mark.as_deref().unwrap_or("no mark");
    let source = row.rule.as_deref();
    match source.filter(|rule| rule.starts_with("derived from ")) {
        Some(source) => out!("{} = {mark} · {source}", row.dimension),
        None => out!("{} = {mark}", row.dimension),
    }
    if let Some(note) = &row.note {
        let at = row.note_at.as_deref().unwrap_or_default();
        out!("  note   “{note}” · from {}", collapse_home(at, home));
    }
    for rule in &row.rules {
        let found = format!("{} → {} · {}", rule.rule, rule.mark, place(rule, home));
        match &rule.passed_over {
            None => out!("  won    {found}"),
            Some(why) => out!("  lost   {found} · {}", describe_loss(why)),
        }
        if let Some(note) = &rule.note {
            out!("         its note: “{note}”");
        }
    }
}

fn place(rule: &RuleMatch, home: &str) -> String {
    let kind = match rule.kind {
        RuleKind::Place => "exact place",
        RuleKind::NameInFolder => "name inside a folder",
        RuleKind::Pattern => "pattern",
        RuleKind::Name => "name",
        RuleKind::NameStart => "start of the name",
        RuleKind::EachFolder => "one mark per folder",
    };
    let at = collapse_home(&rule.at, home);
    match &rule.found_by {
        Evidence::Path => format!("{kind} {at}"),
        Evidence::Program => format!("{kind} {at}, the program"),
        Evidence::WorkingFolder => format!("{kind} {at}, the working folder"),
        Evidence::ProcessName => format!("{kind} {at}, the process"),
        Evidence::Parent { pid, name } => {
            format!("{kind} {at}, from {name} ({pid}) that started it")
        }
    }
}

fn describe_loss(why: &PassedOver) -> String {
    match why {
        PassedOver::OtherHost { host } => format!("only applies on {host}"),
        PassedOver::FollowsLens { lens } => format!("{lens} already answers this"),
        PassedOver::LaterEvidence => {
            "the program is checked before the working folder, then the name, then the parent"
                .into()
        }
        PassedOver::FartherFolder => "a rule closer to the item wins".into(),
        PassedOver::BroaderKind => "a more exact kind of rule wins".into(),
        PassedOver::EveryHost => "a rule for this host wins".into(),
        PassedOver::ShorterPattern => "a longer pattern wins".into(),
        PassedOver::LaterInOrder => {
            "equally specific; the first mark in alphabetical order wins".into()
        }
    }
}

pub(crate) fn describe_reach(reach: &Reach, home: &str) -> String {
    let resources: Vec<&str> = reach.resources.iter().map(|r| r.as_str()).collect();
    let mut text = format!(
        "a {} rule for {} would cover {} on {}",
        reach.dimension,
        collapse_home(&reach.pattern, home),
        resources.join(", "),
        reach.only_on.as_deref().unwrap_or("every host")
    );
    if !reach.followers.is_empty() {
        text += &format!("; {} follows", reach.followers.join(", "));
    }
    if let Some(files) = &reach.files {
        text += &format!("; {} in {} files", format_bytes(files.bytes), files.count);
        if files.kept_count > 0 {
            let kept = format_bytes(files.kept_bytes);
            text += &format!(" ({kept} inside keeps marks from closer rules)");
        }
    }
    if !reach.processes.is_empty() {
        let names: BTreeSet<String> = reach
            .processes
            .iter()
            .map(|process| match &process.mark {
                Some(mark) => format!("{} (now {mark})", process.name),
                None => process.name.clone(),
            })
            .collect();
        let shown: Vec<&str> = names.iter().take(MOST_NAMES).map(String::as_str).collect();
        let more = names.len().saturating_sub(MOST_NAMES);
        text += &format!(
            "; it also marks {} running processes: {}",
            reach.processes.len(),
            shown.join(", ")
        );
        if more > 0 {
            text += &format!(" and {more} more");
        }
    }
    text
}

pub(super) fn from_parent(
    name: &str,
    on: bool,
    apply: bool,
    file: Option<PathBuf>,
    json: bool,
) -> Result<()> {
    let file = file.unwrap_or_else(default_lens_config_path);
    let original =
        std::fs::read(&file).with_context(|| "create the rules first with `heft lenses`")?;
    let engine = LensEngine::from_yaml(&original)?;
    let dimension = super::lens::dimension(engine.config(), name, Resource::Cpu)?;
    let dimension = dimension.dimension.clone();
    let mut config = engine.config().clone();
    let policy = &mut config.dimension_mut(&dimension)?.policy;
    let changes = policy.from_parent != on;
    policy.from_parent = on;
    let processes = if changes {
        let running = Reached::new("local")?.processes()?;
        engine.marks_from_parents(&dimension, &running)?
    } else {
        Vec::new()
    };
    if apply && changes {
        let updated = LensEngine::new(config)?;
        heft_lenses::save_if_unchanged(&file, updated.config(), Some(&original))?;
    }
    emit(
        &json!({"dimension":dimension,"from_parent":on,"saved":apply && changes,"processes":processes}),
        json,
    )?;
    if !apply && changes && !json {
        out!("help: add --apply to save this setting");
    }
    Ok(())
}

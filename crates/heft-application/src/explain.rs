use anyhow::{Context, Result, ensure};
use heft_core::format::expand_home;
use heft_core::listing::ListTarget;
use heft_core::resources::{ProcessInfo, TelemetryDetail};
use heft_core::tree::DiskTree;
use heft_core::{HostId, Resource};
use heft_lenses::{LensEngine, LensExplainRow, ProcessReach, Reach, RuleScope, Seen, process_rule};
use heft_remote::HostTransport;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy)]
pub struct Question<'a> {
    pub target: &'a str,
    pub resource: Option<Resource>,
    pub dimension: Option<&'a str>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Explanation {
    pub host: HostId,
    pub home: String,
    pub resource: Resource,
    pub subject: Subject,
    pub lenses: Vec<LensExplainRow>,
    pub corrections: Vec<Reach>,
    pub parent_marks: Vec<ParentMarks>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    Path(String),
    Process {
        pid: u32,
        name: String,
        exe: Option<String>,
        cwd: Option<String>,
        parent: Option<u32>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParentMarks {
    pub dimension: String,
    pub processes: Vec<ProcessReach>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Explained(Box<Explanation>),
    Choose(Vec<Candidate>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub pid: u32,
    pub name: String,
    pub parent: Option<u32>,
    pub cpu_pct: f32,
    pub memory_bytes: u64,
    pub cwd: Option<String>,
}

pub fn home_of(host: &dyn HostTransport) -> Result<String> {
    let entries = host.list(&ListTarget::Paths(vec!["~".into()]));
    let entries = entries.map_err(|error| anyhow::anyhow!("host did not answer: {error:?}"))?;
    let home = entries.into_iter().next();
    Ok(home.context("host has no home folder")?.path)
}

pub fn lenses_on(lenses: &LensEngine, id: &HostId, host: &dyn HostTransport) -> Result<LensEngine> {
    if id == &HostId::LOCAL {
        return Ok(lenses.clone());
    }
    lenses.at(id, &home_of(host)?)
}

pub fn explain(
    lenses: &LensEngine,
    host: &dyn HostTransport,
    question: Question<'_>,
    tree: Option<&DiskTree>,
) -> Result<Answer> {
    let sample = || -> Result<Vec<ProcessInfo>> {
        let mut processes = host
            .poll_telemetry(TelemetryDetail::Full)?
            .snapshot
            .processes;
        if lenses.host() == &HostId::LOCAL {
            processes.retain(|process| process.pid != std::process::id());
        }
        Ok(processes)
    };
    let target = question.target;
    if target.starts_with(['/', '~']) {
        ensure!(
            question.resource.is_none_or(|r| r == Resource::Disk),
            "a path is explained for disk; give a PID or a program name for {}",
            question.resource.unwrap_or_default().as_str()
        );
        let path = expand_home(target, &lenses.config().home);
        let processes = sample().unwrap_or_default();
        let seen = Seen {
            tree,
            processes: &processes,
        };
        let explained = about_path(lenses, &path, question.dimension, seen)?;
        return Ok(Answer::Explained(Box::new(explained)));
    }
    let resource = question.resource.unwrap_or(Resource::Cpu);
    ensure!(
        resource != Resource::Disk,
        "\"{target}\" is not a path; start it with / or ~"
    );
    let processes = sample()?;
    let pid = target.parse::<u32>().ok();
    let wanted = |process: &&ProcessInfo| match pid {
        Some(pid) => process.pid == pid,
        None => process.name.eq_ignore_ascii_case(target) || process.app_name() == target,
    };
    let found: Vec<&ProcessInfo> = processes.iter().filter(wanted).collect();
    match found.as_slice() {
        [] => anyhow::bail!("no running process is \"{target}\""),
        [process] => {
            let seen = Seen {
                tree,
                processes: &processes,
            };
            let explained = about_process(lenses, process, resource, question.dimension, seen)?;
            Ok(Answer::Explained(Box::new(explained)))
        }
        several => Ok(Answer::Choose(
            several
                .iter()
                .map(|process| Candidate {
                    pid: process.pid,
                    name: process.name.clone(),
                    parent: process.ppid,
                    cpu_pct: process.cpu_pct,
                    memory_bytes: process.effective_memory_bytes(),
                    cwd: process.cwd.clone(),
                })
                .collect(),
        )),
    }
}

pub fn about_path(
    lenses: &LensEngine,
    path: &str,
    dimension: Option<&str>,
    seen: Seen<'_>,
) -> Result<Explanation> {
    let rows = lenses.explain_path(path);
    let rows = only_about(lenses, rows, dimension, Resource::Disk)?;
    Ok(Explanation {
        host: lenses.host().clone(),
        home: lenses.config().home.clone(),
        resource: Resource::Disk,
        subject: Subject::Path(path.to_owned()),
        corrections: corrections(lenses, &rows, path, seen)?,
        parent_marks: Vec::new(),
        lenses: rows,
    })
}

pub fn about_process(
    lenses: &LensEngine,
    process: &ProcessInfo,
    resource: Resource,
    dimension: Option<&str>,
    seen: Seen<'_>,
) -> Result<Explanation> {
    let rows = lenses.explain_process(process, seen.processes, resource);
    let rows = only_about(lenses, rows, dimension, resource)?;
    let mut corrections = corrections(lenses, &rows, &process_rule(process), seen)?;
    for reach in &mut corrections {
        reach.processes.retain(|other| other.pid != process.pid);
    }
    let offered = rows.iter().filter(|row| row.parent_mark.is_some());
    let parent_marks = offered.map(|row| {
        let mut processes = lenses.marks_from_parents(&row.dimension, seen.processes)?;
        processes.retain(|other| other.pid != process.pid);
        Ok(ParentMarks {
            dimension: row.dimension.clone(),
            processes,
        })
    });
    Ok(Explanation {
        host: lenses.host().clone(),
        home: lenses.config().home.clone(),
        resource,
        subject: Subject::Process {
            pid: process.pid,
            name: process.name.clone(),
            exe: process.exe.clone(),
            cwd: process.cwd.clone(),
            parent: process.ppid,
        },
        parent_marks: parent_marks.collect::<Result<_>>()?,
        corrections,
        lenses: rows,
    })
}

fn only_about(
    lenses: &LensEngine,
    rows: Vec<LensExplainRow>,
    dimension: Option<&str>,
    resource: Resource,
) -> Result<Vec<LensExplainRow>> {
    let Some(name) = dimension else {
        return Ok(rows);
    };
    let dim = lenses.config().dimension(name);
    let dim = dim.filter(|dim| rows.iter().any(|row| row.dimension == dim.dimension));
    let known = || {
        let names: Vec<&str> = rows.iter().map(|row| row.dimension.as_str()).collect();
        format!(
            "no {} dimension \"{name}\"; choose from {}",
            resource.as_str(),
            names.join(", ")
        )
    };
    let mut wanted = vec![dim.with_context(known)?.dimension.clone()];
    for row in rows.iter().rev() {
        if let Some(source) = &row.derived_from
            && wanted.contains(&row.dimension)
        {
            wanted.push(source.clone());
        }
    }
    let mut rows = rows;
    rows.retain(|row| wanted.contains(&row.dimension));
    Ok(rows)
}

fn corrections(
    lenses: &LensEngine,
    rows: &[LensExplainRow],
    pattern: &str,
    seen: Seen<'_>,
) -> Result<Vec<Reach>> {
    rows.iter()
        .filter(|row| row.derived_from.is_none())
        .map(|row| {
            lenses.reach(
                &row.dimension,
                &lenses.place(pattern),
                RuleScope::EveryHost,
                seen,
            )
        })
        .collect()
}

use anyhow::{Context, Result, ensure};
use heft_application::review::{Investigation, Match, RuleEvidence, ToolBatch, ToolRule};
use heft_core::{Resource, resources::ProcessInfo, snapshot::HostSnapshot, tree::VirtualTree};
use heft_lenses::{LensEngine, LensRoute};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, io::Write, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    revision: u32,
    rules: Vec<ToolRule>,
}

fn preview(engine: &LensEngine, processes: &[ProcessInfo], draft: Draft) -> Result<ToolBatch> {
    ensure!(
        (1..=64).contains(&draft.rules.len()),
        "Expected 1 to 64 Tool rules"
    );
    let mut rules = Vec::new();
    let before: Vec<_> = processes
        .iter()
        .map(|p| engine.classify_process(p, Resource::Memory))
        .collect();
    for rule in draft.rules {
        ensure!(
            rule.valid(),
            "Expected a Tool label, reason and **/bin/NAME"
        );
        let mut config = engine.config().clone();
        let tool = config
            .dimensions
            .iter_mut()
            .find(|d| d.dimension == "Tool")
            .context("Missing Tool dimension")?;
        tool.marks
            .entry(rule.mark.clone())
            .or_default()
            .push(rule.pattern.clone());
        let candidate = LensEngine::new(config)?;
        let mut matches = Vec::new();
        for (p, old) in processes.iter().zip(&before) {
            let after = candidate.classify_process(p, Resource::Memory);
            if p.effective_memory_bytes() > 0 && old.get("Tool") != after.get("Tool") {
                ensure!(
                    !old.contains_key("Tool") && after.get("Tool") == Some(&rule.mark),
                    "Rule would replace an existing Tool"
                );
                matches.push(Match {
                    pid: p.pid,
                    name: p.name.clone(),
                    bytes: p.effective_memory_bytes(),
                    executable: p.exe.clone().context("Expected an executable path")?,
                    activity: after.get("Activity").cloned(),
                });
            }
        }
        ensure!(
            !matches.is_empty(),
            "No newly classified processes for {}",
            rule.pattern
        );
        rules.push(RuleEvidence { rule, matches });
    }
    let mut totals = BTreeMap::new();
    for (p, marks) in processes.iter().zip(&before) {
        if let Some(mark) = marks.get("Tool") {
            *totals.entry(mark.clone()).or_insert(0u64) += p.effective_memory_bytes();
        }
    }
    Ok(ToolBatch {
        before: Some(totals),
        revision: draft.revision,
        rules,
    })
}

pub(crate) struct Record<'a> {
    pub saved: &'a HostSnapshot,
    pub resource: Resource,
    pub route: &'a LensRoute,
    pub engine: &'a LensEngine,
    pub view: String,
    pub note: String,
    pub proposal: Option<&'a Path>,
}

impl Record<'_> {
    pub fn append(self, tree: &VirtualTree) -> Result<()> {
        let Some(path) = std::env::var_os("HEFT_FOLLOW_LOG") else {
            ensure!(
                self.proposal.is_none() && self.note.is_empty(),
                "Set HEFT_FOLLOW_LOG to a private session file"
            );
            return Ok(());
        };
        ensure!(
            heft_config::review::enabled(),
            "Agent review is off. Enable it in Settings → General & Theme on this machine."
        );
        ensure!(
            matches!(self.resource, Resource::Cpu | Resource::Memory),
            "Follow sessions support CPU and memory reports"
        );
        let meta = &self.saved.meta;
        let batch = if let Some(file) = self.proposal {
            ensure!(
                self.resource == Resource::Memory
                    && self.route.filters.len() == 1
                    && self.route.filters.get("Tool") == Some(&None),
                "Use --resource memory --focus Tool= to review rules"
            );
            let processes = &self
                .saved
                .telemetry
                .as_ref()
                .context("Missing telemetry")?
                .processes;
            Some(preview(
                self.engine,
                processes,
                serde_json::from_slice(&fs::read(file)?)?,
            )?)
        } else {
            None
        };
        let report = Investigation {
            machine: meta.host_name.clone(),
            snapshot: meta.id.clone(),
            captured: meta.created_at_ms,
            recorded: chrono::Utc::now().timestamp_millis(),
            command: std::iter::once(
                std::env::args()
                    .next()
                    .and_then(|a| {
                        Path::new(&a)
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| "heft".into()),
            )
            .chain(std::env::args().skip(1))
            .collect::<Vec<_>>()
            .join(" "),
            note: self.note,
            view: if self.view.is_empty() {
                self.resource.label().into()
            } else {
                format!(
                    "{} · {}",
                    self.resource.label(),
                    if self.view == "Tool=" {
                        "Unmarked tools"
                    } else {
                        &self.view
                    }
                )
            },
            tree: tree.clone(),
            batch,
        };
        ensure!(report.valid(), "Invalid report or overlapping Tool rules");
        let mut line = serde_json::to_vec(&report)?;
        line.push(b'\n');
        ensure!(
            line.len() <= 1024 * 1024,
            "Report too large. Narrow the view with --focus"
        );
        fs::OpenOptions::new()
            .append(true)
            .open(path)?
            .write_all(&line)?;
        Ok(())
    }
}

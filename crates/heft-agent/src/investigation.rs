use anyhow::{Context, Result, ensure};
use heft_core::{
    resources::ProcessInfo,
    snapshot::{ChangeResource, HostSnapshot},
    tree::VirtualTree,
};
use heft_lenses::{LensEngine, LensRoute, ProcessMetric};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Write,
    path::Path,
};

#[derive(Debug, Serialize, Deserialize, PartialEq, Clone)]
#[serde(deny_unknown_fields)]
pub struct ToolRule {
    pub mark: String,
    pub pattern: String,
    pub why: String,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RuleEvidence {
    pub rule: ToolRule,
    pub matches: Vec<Match>,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Match {
    pub pid: u32,
    pub name: String,
    pub bytes: u64,
    pub executable: String,
    pub activity: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolBatch {
    #[serde(default)]
    pub before: Option<BTreeMap<String, u64>>,
    pub revision: u32,
    pub rules: Vec<RuleEvidence>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    revision: u32,
    rules: Vec<ToolRule>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Investigation {
    pub machine: String,
    pub snapshot: String,
    pub captured: i64,
    pub recorded: i64,
    pub command: String,
    pub note: String,
    pub view: String,
    pub tree: VirtualTree,
    pub batch: Option<ToolBatch>,
}

pub fn agent_review_enabled() -> bool {
    review_enabled_at(&heft_config::destinations::settings_path())
}

fn review_enabled_at(path: &Path) -> bool {
    #[derive(Deserialize)]
    struct Settings {
        experimental_agent_review: bool,
    }
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_yaml_ng::from_str::<Settings>(&s).ok())
        .is_some_and(|s| s.experimental_agent_review)
}

fn clean(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 1024
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

impl ToolRule {
    fn valid(&self) -> bool {
        let Some(name) = self.pattern.strip_prefix("**/bin/") else {
            return false;
        };
        clean(&self.mark)
            && clean(&self.why)
            && clean(name)
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
            && !matches!(name, "." | "..")
    }
}

impl ToolBatch {
    fn valid(&self, total: u64) -> bool {
        let mut seen = HashSet::new();
        let mut bytes = 0u64;
        self.revision > 0
            && (1..=64).contains(&self.rules.len())
            && self.rules.iter().all(|row| {
                row.rule.valid()
                    && !row.matches.is_empty()
                    && row.matches.iter().all(|p| {
                        let Some(sum) = bytes.checked_add(p.bytes) else {
                            return false;
                        };
                        bytes = sum;
                        seen.insert(p.pid)
                            && clean(&p.name)
                            && clean(&p.executable)
                            && p.executable.ends_with(&row.rule.pattern[2..])
                            && p.activity.as_deref().is_none_or(clean)
                            && bytes <= total
                    })
            })
    }
}

impl Investigation {
    pub fn valid(&self) -> bool {
        let nodes = &self.tree.nodes;
        let Some(root) = nodes.get(self.tree.root) else {
            return false;
        };
        if !clean(&self.machine)
            || !clean(&self.snapshot)
            || !clean(&self.command)
            || !clean(&self.view)
            || (!self.note.is_empty() && !clean(&self.note))
            || root.parent.is_some()
            || self
                .batch
                .as_ref()
                .is_some_and(|b| !self.tree.is_byte_unit || !b.valid(root.size))
        {
            return false;
        }
        let mut seen = HashSet::new();
        let mut stack = vec![(self.tree.root, 0)];
        while let Some((id, depth)) = stack.pop() {
            if !seen.insert(id) || depth > 64 || nodes[id].id != id {
                return false;
            }
            for &child in &nodes[id].children {
                if nodes.get(child).is_none_or(|n| n.parent != Some(id)) {
                    return false;
                }
                stack.push((child, depth + 1));
            }
        }
        seen.len() == nodes.len()
    }
}

fn preview(engine: &LensEngine, processes: &[ProcessInfo], draft: Draft) -> Result<ToolBatch> {
    ensure!(
        (1..=64).contains(&draft.rules.len()),
        "Expected 1 to 64 Tool rules"
    );
    let mut rules = Vec::new();
    let before: Vec<_> = processes
        .iter()
        .map(|p| engine.classify_process(p, ProcessMetric::Memory))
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
            let after = candidate.classify_process(p, ProcessMetric::Memory);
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
    pub resource: ChangeResource,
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
            agent_review_enabled(),
            "Agent review is off. Enable it in Settings → General & Theme on this machine."
        );
        ensure!(
            self.resource != ChangeResource::Disk,
            "Follow sessions support CPU and memory reports"
        );
        let meta = &self.saved.meta;
        let batch = if let Some(file) = self.proposal {
            ensure!(
                self.resource == ChangeResource::Memory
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_opt_in_allows_reporting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.yaml");
        assert!(!review_enabled_at(&path));
        for (settings, enabled) in [
            ("theme: Obsidian", false),
            ("theme: Obsidian\nexperimental_agent_review: true", true),
            ("experimental_agent_review: false", false),
            ("experimental_agent_review: [", false),
        ] {
            fs::write(&path, settings).unwrap();
            assert_eq!(review_enabled_at(&path), enabled);
        }
    }
}

use heft_core::{AmountUnit, tree::VirtualTree};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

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

fn clean(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 1024
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

impl ToolRule {
    pub fn valid(&self) -> bool {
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
                .is_some_and(|b| self.tree.unit != AmountUnit::Bytes || !b.valid(root.size))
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

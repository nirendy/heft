use crate::types::{DeriveRule, DimensionDef, DimensionPolicy};
use anyhow::{Result, bail};
use globset::{GlobBuilder, GlobMatcher};
use heft_core::format::{collapse_home, expand_home, normalize_path};
use heft_core::{HostId, Resource};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::ControlFlow::{self, Break, Continue};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleKind {
    Place,
    NameInFolder,
    Pattern,
    Name,
    NameStart,
    EachFolder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleHit {
    pub mark: String,
    pub rule: String,
    pub kind: RuleKind,
    pub host: Option<String>,
    pub length: usize,
}

pub const NOTE_SEPARATOR: &str = " · ";

pub(crate) fn joined_notes<'a>(notes: impl Iterator<Item = &'a str>) -> String {
    notes
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join(NOTE_SEPARATOR)
}

type Rank = (Reverse<bool>, Reverse<usize>);

impl RuleHit {
    pub fn is_same_decision(&self, other: &Self) -> bool {
        self.mark == other.mark && self.rule == other.rule
    }

    pub fn rank(&self) -> Rank {
        (Reverse(self.host.is_some()), Reverse(self.length))
    }
}

#[derive(Debug, Clone)]
struct EachRule {
    rule: String,
    host: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct RuleSet {
    exact: HashMap<String, Vec<Arc<RuleHit>>>,
    within: HashMap<String, Vec<(String, Arc<RuleHit>)>>,
    globs: Vec<(GlobMatcher, Arc<RuleHit>)>,
    names: HashMap<String, Vec<Arc<RuleHit>>>,
    prefixes: Vec<(String, Arc<RuleHit>)>,
    each: HashMap<String, Vec<EachRule>>,
}

impl RuleSet {
    pub fn for_each_hit(&self, path: &str, mut accept: impl FnMut(Arc<RuleHit>)) {
        let _ = self.visit::<()>(path, |hit| {
            accept(hit);
            Continue(())
        });
    }

    fn visit<B>(
        &self,
        path: &str,
        mut visit: impl FnMut(Arc<RuleHit>) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        self.at_place(path).cloned().try_for_each(&mut visit)?;
        let (parent, name) = split_path(path);
        self.in_folder(path, name)
            .cloned()
            .try_for_each(&mut visit)?;
        self.by_pattern(path).cloned().try_for_each(&mut visit)?;
        self.named(name).cloned().try_for_each(&mut visit)?;
        self.by_start(name).cloned().try_for_each(&mut visit)?;
        self.per_folder(parent, name).try_for_each(visit)
    }

    fn at_place(&self, path: &str) -> impl Iterator<Item = &Arc<RuleHit>> {
        self.exact.get(path).into_iter().flatten()
    }

    fn in_folder<'a>(
        &'a self,
        path: &'a str,
        name: &str,
    ) -> impl Iterator<Item = &'a Arc<RuleHit>> + use<'a> {
        let folders = self.within.get(name).into_iter().flatten();
        folders
            .filter(move |(folder, _)| path.starts_with(folder.as_str()))
            .map(|(_, hit)| hit)
    }

    fn by_pattern<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a Arc<RuleHit>> {
        let globs = self.globs.iter();
        globs
            .filter(move |(matcher, _)| matcher.is_match(path))
            .map(|(_, hit)| hit)
    }

    pub fn named(&self, name: &str) -> impl Iterator<Item = &Arc<RuleHit>> + use<'_> {
        self.names.get(name).into_iter().flatten()
    }

    fn by_start<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Arc<RuleHit>> {
        let prefixes = self.prefixes.iter();
        prefixes
            .filter(move |(stem, _)| name.starts_with(stem.as_str()))
            .map(|(_, hit)| hit)
    }

    fn per_folder<'a>(
        &'a self,
        parent: Option<&str>,
        name: &'a str,
    ) -> impl Iterator<Item = Arc<RuleHit>> + use<'a> {
        let rules = parent.and_then(|parent| self.each.get(parent));
        rules.into_iter().flatten().map(move |each| {
            Arc::new(RuleHit {
                mark: product_name(name).to_string(),
                rule: each.rule.clone(),
                kind: RuleKind::EachFolder,
                host: each.host.clone(),
                length: 0,
            })
        })
    }

    fn add(&mut self, pattern: &str, hit: impl Fn(RuleKind, usize) -> Arc<RuleHit>) -> Result<()> {
        if let Some(rule) = extract_name_rule(pattern) {
            match rule {
                NameRule::Whole(name) => {
                    let known = self.names.entry(name.to_string()).or_default();
                    known.push(hit(RuleKind::Name, 0));
                }
                NameRule::Prefix(stem) => {
                    let rule = hit(RuleKind::NameStart, stem.len());
                    self.prefixes.push((stem.to_string(), rule));
                }
            }
        } else if let Some((folder, name)) = extract_folder_rule(pattern) {
            let folder = format!("{}/", normalize_path(folder));
            let rule = hit(RuleKind::NameInFolder, folder.len());
            let known = self.within.entry(name.to_string()).or_default();
            known.push((folder, rule));
        } else if let Some(place) = extract_place(pattern) {
            let known = self.exact.entry(normalize_path(place)).or_default();
            known.push(hit(RuleKind::Place, 0));
        } else {
            let glob = GlobBuilder::new(pattern).literal_separator(true).build()?;
            let rule = hit(RuleKind::Pattern, pattern.len());
            self.globs.push((glob.compile_matcher(), rule));
        }
        Ok(())
    }

    fn sort(&mut self) {
        for hits in self.exact.values_mut().chain(self.names.values_mut()) {
            hits.sort_by_key(|hit| hit.rank());
        }
        for folders in self.within.values_mut() {
            folders.sort_by_key(|(_, hit)| hit.rank());
        }
        self.globs.sort_by_key(|(_, hit)| hit.rank());
        self.prefixes.sort_by_key(|(_, hit)| hit.rank());
        for rules in self.each.values_mut() {
            rules.sort_by_key(|each| Reverse(each.host.is_some()));
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompiledDimension {
    pub name: String,
    pub derive: Option<DeriveRule>,
    pub from_parent: bool,
    pub rules: RuleSet,
    pub elsewhere: BTreeMap<String, RuleSet>,
    pub notes: Option<Box<RuleSet>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedNote {
    pub text: String,
    pub for_every_host: bool,
}

impl CompiledDimension {
    pub fn resolve(&self, path: &str) -> Option<Arc<RuleHit>> {
        self.rules.visit(path, Break).break_value()
    }

    pub fn conflicting_marks(&self, path: &str) -> Option<Vec<String>> {
        let mut winner = None;
        let mut marks = BTreeSet::new();
        self.rules.for_each_hit(path, |hit| {
            let first = winner.get_or_insert_with(|| hit.clone());
            let same_length = hit.length == first.length || hit.kind == RuleKind::Pattern;
            if hit.kind == first.kind && hit.host == first.host && same_length {
                marks.insert(hit.mark.clone());
            }
        });
        (marks.len() > 1).then(|| marks.into_iter().collect())
    }

    pub fn placed_notes(&self, path: &str) -> Vec<PlacedNote> {
        let mut found: Vec<PlacedNote> = Vec::new();
        let Some(notes) = &self.notes else {
            return found;
        };
        let mut hits = Vec::new();
        notes.for_each_hit(path, |hit| hits.push(hit));
        while let Some(first) = hits.first().cloned() {
            let is_equal =
                |hit: &Arc<RuleHit>| hit.kind == first.kind && hit.rank() == first.rank();
            let texts = hits
                .iter()
                .filter(|hit| is_equal(hit))
                .map(|hit| hit.mark.as_str());
            found.push(PlacedNote {
                text: joined_notes(texts),
                for_every_host: first.host.is_none(),
            });
            hits.retain(|hit| hit.host.is_some() != first.host.is_some());
        }
        found
    }

    pub fn explained_rule(&self, path: &str, note: &PlacedNote) -> Option<Arc<RuleHit>> {
        let mut first = None;
        let direct = self.rules.visit(path, |hit| {
            if hit.host.is_none() || !note.for_every_host {
                return Break(hit);
            }
            first.get_or_insert(hit);
            Continue(())
        });
        direct.break_value().or(first)
    }

    pub fn note(&self, path: &str) -> Option<String> {
        self.notes.as_ref()?;
        let decision = self.resolve(path);
        let mut notes = self.placed_notes(path).into_iter();
        let note = notes.find(|note| self.explained_rule(path, note) == decision);
        Some(note?.text)
    }
}

pub fn split_host(rule: &str) -> (Option<&str>, &str) {
    let starts = [":/", ":~/", ":**/"].into_iter();
    let Some(colon) = starts.filter_map(|start| rule.find(start)).min() else {
        return (None, rule);
    };
    let (host, pattern) = (&rule[..colon], &rule[colon + 1..]);
    let is_host = !host.is_empty() && !host.contains(['/', '~']) && !has_glob_meta(host);
    if is_host && extract_name_rule(rule).is_none() {
        (Some(host), pattern)
    } else {
        (None, rule)
    }
}

fn split_path(path: &str) -> (Option<&str>, &str) {
    match path.rsplit_once('/') {
        Some(("", "")) | None => (None, path),
        Some(("", name)) => (Some("/"), name),
        Some((parent, name)) => (Some(parent), name),
    }
}

fn product_name(name: &str) -> &str {
    [".app", ".framework", ".plist"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .filter(|stem| !stem.is_empty())
        .unwrap_or(name)
}

pub fn order_dimensions(defs: &[DimensionDef]) -> Result<Vec<DimensionDef>> {
    let by_name: HashMap<&str, &DimensionDef> =
        defs.iter().map(|d| (d.dimension.as_str(), d)).collect();
    let mut ordered = Vec::with_capacity(defs.len());
    let mut visiting = HashSet::new();
    let mut done = HashSet::new();

    fn visit<'a>(
        name: &'a str,
        by_name: &HashMap<&'a str, &'a DimensionDef>,
        visiting: &mut HashSet<&'a str>,
        done: &mut HashSet<&'a str>,
        ordered: &mut Vec<DimensionDef>,
    ) -> Result<()> {
        if done.contains(name) {
            return Ok(());
        }
        if !visiting.insert(name) {
            bail!("Derived dimensions contain a cycle involving '{name}'");
        }
        let def = by_name
            .get(name)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("Unknown dimension '{name}'"))?;
        if let Some(derive) = &def.derive {
            if !by_name.contains_key(derive.from.as_str()) {
                bail!(
                    "Dimension '{}' derives from unknown dimension '{}'",
                    def.dimension,
                    derive.from
                );
            }
            visit(&derive.from, by_name, visiting, done, ordered)?;
        }
        visiting.remove(name);
        done.insert(name);
        ordered.push(def.clone());
        Ok(())
    }

    for def in defs {
        visit(
            &def.dimension,
            &by_name,
            &mut visiting,
            &mut done,
            &mut ordered,
        )?;
    }
    Ok(ordered)
}

pub fn applicable_dimensions(defs: &[DimensionDef], resource: Resource) -> Vec<DimensionDef> {
    let mut available: HashSet<String> = defs
        .iter()
        .filter(|d| d.policy.resources.is_empty() || d.policy.resources.contains(&resource))
        .map(|d| d.dimension.clone())
        .collect();

    loop {
        let mut changed = false;
        for def in defs {
            if let Some(derive) = &def.derive
                && available.contains(&def.dimension)
                && !available.contains(&derive.from)
            {
                available.remove(&def.dimension);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    defs.iter()
        .filter(|d| available.contains(&d.dimension))
        .cloned()
        .collect()
}

fn has_glob_meta(s: &str) -> bool {
    s.contains('*') || s.contains('?') || s.contains('[') || s.contains('{')
}

enum NameRule<'a> {
    Whole(&'a str),
    Prefix(&'a str),
}

fn extract_name_rule(pattern: &str) -> Option<NameRule<'_>> {
    let name = pattern.strip_prefix("**/").unwrap_or(pattern);
    let name = name.strip_suffix("/**").unwrap_or(name);
    if name.contains('/') {
        return None;
    }
    let (stem, prefix) = match name.strip_suffix('*') {
        Some(stem) => (stem, true),
        None => (name, false),
    };
    if stem.is_empty() || has_glob_meta(stem) {
        None
    } else if prefix {
        Some(NameRule::Prefix(stem))
    } else {
        Some(NameRule::Whole(stem))
    }
}

pub fn expand_braces(pattern: &str) -> Vec<String> {
    let Some((head, (choices, tail))) = pattern
        .split_once('{')
        .and_then(|(head, rest)| Some((head, rest.split_once('}')?)))
    else {
        return vec![pattern.to_string()];
    };
    let tails = expand_braces(tail);
    choices
        .split(',')
        .flat_map(|choice| {
            tails
                .iter()
                .map(move |tail| format!("{head}{choice}{tail}"))
        })
        .collect()
}

fn extract_folder_rule(pattern: &str) -> Option<(&str, &str)> {
    let pattern = pattern.strip_suffix("/**").unwrap_or(pattern);
    let (folder, name) = pattern.rsplit_once("/**/")?;
    (!folder.is_empty() && !name.contains('/') && !has_glob_meta(folder) && !has_glob_meta(name))
        .then_some((folder, name))
}

fn extract_place(pattern: &str) -> Option<&str> {
    let folder = pattern.strip_suffix("/**").unwrap_or(pattern);
    let place = if folder.is_empty() { pattern } else { folder };
    (!has_glob_meta(place)).then_some(place)
}

pub fn compile_dimension(
    def: &DimensionDef,
    home: &str,
    host: &HostId,
) -> Result<CompiledDimension> {
    let mut rules = RuleSet::default();
    let mut elsewhere: BTreeMap<String, RuleSet> = BTreeMap::new();

    for (mark, patterns) in &def.marks {
        for raw in patterns {
            for expanded in expand_braces(raw) {
                let (only_on, pattern) = split_host(&expanded);
                let set = match only_on.filter(|name| *name != host.name()) {
                    Some(other) => elsewhere.entry(other.to_owned()).or_default(),
                    None => &mut rules,
                };
                set.add(&expand_home(pattern, home), |kind, length| {
                    Arc::new(RuleHit {
                        mark: mark.clone(),
                        rule: raw.clone(),
                        kind,
                        host: only_on.map(str::to_owned),
                        length,
                    })
                })?;
            }
        }
    }

    for raw in &def.each {
        let (only_on, pattern) = split_host(raw);
        let expanded = expand_home(pattern, home);
        let parent = expanded.trim_end_matches("/*").trim_end_matches('/');
        if parent.is_empty() {
            continue;
        }
        let parent = normalize_path(parent);
        let scope = only_on.map_or(String::new(), |name| format!("{name}:"));
        let rule = EachRule {
            rule: format!("each {scope}{}/*", collapse_home(&parent, home)),
            host: only_on.map(str::to_owned),
        };
        let set = match only_on.filter(|name| *name != host.name()) {
            Some(other) => elsewhere.entry(other.to_owned()).or_default(),
            None => &mut rules,
        };
        let known = set.each.entry(parent).or_default();
        if known.iter().all(|each| each.rule != rule.rule) {
            known.push(rule);
        }
    }

    rules.sort();
    elsewhere.values_mut().for_each(RuleSet::sort);

    let derive = def.derive.clone().map(|mut rule| {
        for (source, mark) in rule.map.clone() {
            rule.map
                .entry(product_name(&source).to_string())
                .or_insert(mark);
        }
        rule
    });

    Ok(CompiledDimension {
        name: def.dimension.clone(),
        derive,
        from_parent: def.policy.from_parent,
        rules,
        elsewhere,
        notes: compile_notes(def, home, host)?,
    })
}

fn compile_notes(def: &DimensionDef, home: &str, host: &HostId) -> Result<Option<Box<RuleSet>>> {
    if def.notes.is_empty() {
        return Ok(None);
    }
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (rule, note) in &def.notes {
        texts.entry(note.clone()).or_default().push(rule.clone());
    }
    let notes = DimensionDef {
        dimension: def.dimension.clone(),
        policy: DimensionPolicy::default(),
        marks: texts,
        each: Vec::new(),
        derive: None,
        notes: BTreeMap::new(),
    };
    Ok(Some(Box::new(compile_dimension(&notes, home, host)?.rules)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(marks: &[(&str, &[&str])], each: &[&str]) -> CompiledDimension {
        let def = DimensionDef {
            dimension: "Tool".into(),
            policy: DimensionPolicy::default(),
            marks: marks
                .iter()
                .map(|(mark, rules)| {
                    let rules = rules.iter().map(|rule| rule.to_string()).collect();
                    (mark.to_string(), rules)
                })
                .collect(),
            each: each.iter().map(|rule| rule.to_string()).collect(),
            derive: None,
            notes: BTreeMap::new(),
        };
        compile_dimension(&def, "/Users/example", &HostId::LOCAL).unwrap()
    }

    fn mark(dim: &CompiledDimension, path: &str) -> Option<String> {
        dim.resolve(path).map(|hit| hit.mark.clone())
    }

    #[test]
    fn named_rules_refine_each_and_prefer_the_longest_prefix() {
        let dim = tool(
            &[
                ("Browser", &["com.apple.Safari*"]),
                ("Codex", &["com.openai.codex"]),
                ("macOS", &["com.apple.*"]),
            ],
            &["~/Library/Caches/*", "/Applications/*"],
        );
        let cache = |name: &str| mark(&dim, &format!("/Users/example/Library/Caches/{name}"));
        assert_eq!(cache("com.openai.codex").as_deref(), Some("Codex"));
        assert_eq!(cache("com.apple.Safari.WebApp").as_deref(), Some("Browser"));
        assert_eq!(cache("com.apple.finder.plist").as_deref(), Some("macOS"));
        assert_eq!(
            cache("dev.example.tool").as_deref(),
            Some("dev.example.tool")
        );
        assert_eq!(
            mark(&dim, "/Applications/Slack.app").as_deref(),
            Some("Slack")
        );
        assert_eq!(mark(&dim, "/"), None);
    }

    #[test]
    fn braces_expand_and_folder_rules_only_apply_inside_that_folder() {
        let dim = tool(
            &[
                ("Installed", &["~/.tools/**/node_modules"]),
                ("Node", &["~/{repos,src}/**/{node_modules,.pnpm}"]),
            ],
            &[],
        );
        let at = |path: &str| mark(&dim, &format!("/Users/example/{path}"));
        assert_eq!(at("repos/app/node_modules").as_deref(), Some("Node"));
        assert_eq!(at("src/a/b/.pnpm").as_deref(), Some("Node"));
        assert_eq!(at(".tools/x/node_modules").as_deref(), Some("Installed"));
        assert_eq!(at("other/node_modules"), None);
        assert_eq!(at("repos-old/app/node_modules"), None);
    }

    #[test]
    fn only_equally_specific_rules_conflict() {
        let dim = tool(
            &[
                ("Python", &["**/uv*", "/opt/*/lib"]),
                ("Rust", &["/opt/x/*", "~/shared", "box:~/one"]),
                ("uv", &["~/.local/share/uv/**", "~/shared/**", "~/one"]),
            ],
            &["~/.local/share/*"],
        );
        let uv = "/Users/example/.local/share/uv";
        assert_eq!(mark(&dim, uv).as_deref(), Some("uv"));
        assert_eq!(dim.conflicting_marks(uv), None);
        assert_eq!(
            dim.conflicting_marks("/opt/x/lib"),
            Some(vec!["Python".into(), "Rust".into()])
        );
        let shared = "/Users/example/shared";
        assert_eq!(mark(&dim, shared).as_deref(), Some("Rust"));
        assert_eq!(
            dim.conflicting_marks(shared),
            Some(vec!["Rust".into(), "uv".into()])
        );
        assert_eq!(dim.conflicting_marks("/Users/example/one"), None);
    }

    #[test]
    fn test_order_dimensions_detects_cycle() {
        let a = DimensionDef {
            dimension: "A".into(),
            policy: DimensionPolicy::default(),
            marks: BTreeMap::new(),
            each: vec![],
            derive: Some(DeriveRule {
                from: "B".into(),
                map: BTreeMap::new(),
            }),
            notes: BTreeMap::new(),
        };
        let b = DimensionDef {
            dimension: "B".into(),
            policy: DimensionPolicy::default(),
            marks: BTreeMap::new(),
            each: vec![],
            derive: Some(DeriveRule {
                from: "A".into(),
                map: BTreeMap::new(),
            }),
            notes: BTreeMap::new(),
        };
        assert!(order_dimensions(&[a, b]).is_err());
    }
}

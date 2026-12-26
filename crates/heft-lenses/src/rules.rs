use crate::types::{DeriveRule, DimensionDef, DimensionPolicy};
use anyhow::{Result, bail};
use globset::{GlobBuilder, GlobMatcher};
use heft_core::Resource;
use heft_core::format::{collapse_home, expand_home, normalize_path};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleHit {
    pub mark: String,
    pub rule: String,
}

#[derive(Debug, Clone)]
pub struct CompiledGlob {
    pub hit: RuleHit,
    pub matcher: GlobMatcher,
}

#[derive(Debug, Clone)]
pub struct CompiledDimension {
    pub name: String,
    pub derive: Option<DeriveRule>,
    pub exact: HashMap<String, RuleHit>,
    pub within: HashMap<String, Vec<(String, RuleHit)>>,
    pub names: HashMap<String, RuleHit>,
    pub prefixes: Vec<(String, RuleHit)>,
    pub globs: Vec<CompiledGlob>,
    pub each_parents: HashSet<String>,
    pub notes: Option<Box<CompiledDimension>>,
}

impl CompiledDimension {
    fn by_name(&self, name: &str) -> Option<&RuleHit> {
        self.names.get(name).or_else(|| {
            self.prefixes
                .iter()
                .find(|(prefix, _)| name.starts_with(prefix.as_str()))
                .map(|(_, hit)| hit)
        })
    }

    fn by_folder(&self, path: &str, name: &str) -> Option<&RuleHit> {
        self.within
            .get(name)?
            .iter()
            .find(|(folder, _)| path.starts_with(folder.as_str()))
            .map(|(_, hit)| hit)
    }

    fn by_glob<'a>(&'a self, path: &'a str) -> impl Iterator<Item = &'a RuleHit> {
        self.globs
            .iter()
            .filter(move |glob| glob.matcher.is_match(path))
            .map(|glob| &glob.hit)
    }

    pub fn resolve(&self, path: &str, home: &str) -> Option<RuleHit> {
        let (parent, name) = split_path(path);
        self.exact
            .get(path)
            .or_else(|| self.by_folder(path, name))
            .or_else(|| self.by_glob(path).next())
            .or_else(|| self.by_name(name))
            .cloned()
            .or_else(|| {
                let parent = parent.filter(|p| self.each_parents.contains(*p))?;
                Some(RuleHit {
                    mark: product_name(name).to_string(),
                    rule: format!("each {}/*", collapse_home(parent, home)),
                })
            })
    }

    pub fn conflicting_marks(&self, path: &str) -> Option<Vec<String>> {
        if self.exact.contains_key(path) || self.by_folder(path, split_path(path).1).is_some() {
            return None;
        }
        let marks: BTreeSet<&str> = self.by_glob(path).map(|hit| hit.mark.as_str()).collect();
        (marks.len() > 1).then(|| marks.into_iter().map(str::to_string).collect())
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

fn extract_subtree_prefix(pattern: &str) -> Option<&str> {
    let prefix = pattern.strip_suffix("/**")?;
    if prefix.is_empty() || has_glob_meta(prefix) {
        None
    } else {
        Some(prefix)
    }
}

pub fn compile_dimension(def: &DimensionDef, home: &str) -> Result<CompiledDimension> {
    let mut exact = HashMap::new();
    let mut within: HashMap<String, Vec<(String, RuleHit)>> = HashMap::new();
    let mut names = HashMap::new();
    let mut prefixes: Vec<(String, RuleHit)> = Vec::new();
    let mut globs = Vec::new();
    let mut each_parents = HashSet::new();

    for (mark, patterns) in &def.marks {
        for (raw, expanded) in patterns.iter().flat_map(|raw| {
            expand_braces(raw)
                .into_iter()
                .map(move |one| (raw, expand_home(&one, home)))
        }) {
            let hit = || RuleHit {
                mark: mark.clone(),
                rule: raw.clone(),
            };
            if let Some(rule) = extract_name_rule(&expanded) {
                match rule {
                    NameRule::Whole(name) => {
                        names.entry(name.to_string()).or_insert_with(hit);
                    }
                    NameRule::Prefix(stem) => prefixes.push((stem.to_string(), hit())),
                }
            } else if let Some((folder, name)) = extract_folder_rule(&expanded) {
                within
                    .entry(name.to_string())
                    .or_default()
                    .push((format!("{}/", normalize_path(folder)), hit()));
            } else if let Some(prefix) = extract_subtree_prefix(&expanded) {
                exact.entry(normalize_path(prefix)).or_insert_with(hit);
            } else if !has_glob_meta(&expanded) {
                exact.entry(normalize_path(&expanded)).or_insert_with(hit);
            } else {
                let glob = GlobBuilder::new(&expanded)
                    .literal_separator(true)
                    .build()?
                    .compile_matcher();
                globs.push(CompiledGlob {
                    hit: hit(),
                    matcher: glob,
                });
            }
        }
    }

    for raw in &def.each {
        let expanded = expand_home(raw, home);
        let parent = expanded.trim_end_matches("/*").trim_end_matches('/');
        if !parent.is_empty() {
            each_parents.insert(normalize_path(parent));
        }
    }

    for folders in within.values_mut() {
        folders.sort_by_key(|(folder, _)| std::cmp::Reverse(folder.len()));
    }
    globs.sort_by_key(|glob: &CompiledGlob| std::cmp::Reverse(glob.matcher.glob().glob().len()));
    prefixes.sort_by_key(|(stem, _)| std::cmp::Reverse(stem.len()));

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
        exact,
        within,
        names,
        prefixes,
        globs,
        each_parents,
        notes: compile_notes(def, home)?,
    })
}

fn compile_notes(def: &DimensionDef, home: &str) -> Result<Option<Box<CompiledDimension>>> {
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
    Ok(Some(Box::new(compile_dimension(&notes, home)?)))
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
        compile_dimension(&def, "/Users/example").unwrap()
    }

    fn mark(dim: &CompiledDimension, path: &str) -> Option<String> {
        dim.resolve(path, "/Users/example").map(|hit| hit.mark)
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
                ("Rust", &["/opt/x/*"]),
                ("uv", &["~/.local/share/uv/**"]),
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

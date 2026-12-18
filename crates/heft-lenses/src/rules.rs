use crate::types::{DeriveRule, DimensionDef, ResourceKind};
use anyhow::{Result, bail};
use globset::{GlobBuilder, GlobMatcher};
use heft_core::format::{expand_home, normalize_path};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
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
    pub names: HashMap<String, RuleHit>,
    pub globs: Vec<CompiledGlob>,
    pub each_parents: HashSet<String>,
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

pub fn applicable_dimensions(defs: &[DimensionDef], resource: ResourceKind) -> Vec<DimensionDef> {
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

fn extract_dir_name_pattern(pattern: &str) -> Option<&str> {
    let inner = pattern.strip_prefix("**/")?.strip_suffix("/**")?;
    if inner.is_empty() || inner.contains('/') || has_glob_meta(inner) {
        None
    } else {
        Some(inner)
    }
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
    let mut names = HashMap::new();
    let mut globs = Vec::new();
    let mut each_parents = HashSet::new();

    for (mark, patterns) in &def.marks {
        for raw in patterns {
            let expanded = expand_home(raw, home);
            if let Some(dir_name) = extract_dir_name_pattern(&expanded) {
                names
                    .entry(dir_name.to_string())
                    .or_insert_with(|| RuleHit {
                        mark: mark.clone(),
                        rule: raw.clone(),
                    });
            } else if let Some(prefix) = extract_subtree_prefix(&expanded) {
                exact
                    .entry(normalize_path(prefix))
                    .or_insert_with(|| RuleHit {
                        mark: mark.clone(),
                        rule: raw.clone(),
                    });
            } else if !has_glob_meta(&expanded) {
                exact
                    .entry(normalize_path(&expanded))
                    .or_insert_with(|| RuleHit {
                        mark: mark.clone(),
                        rule: raw.clone(),
                    });
            } else {
                let glob = GlobBuilder::new(&expanded)
                    .literal_separator(true)
                    .build()?
                    .compile_matcher();
                globs.push(CompiledGlob {
                    hit: RuleHit {
                        mark: mark.clone(),
                        rule: raw.clone(),
                    },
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

    Ok(CompiledDimension {
        name: def.dimension.clone(),
        derive: def.derive.clone(),
        exact,
        names,
        globs,
        each_parents,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::DimensionPolicy;
    use std::collections::BTreeMap;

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
        };
        assert!(order_dimensions(&[a, b]).is_err());
    }
}

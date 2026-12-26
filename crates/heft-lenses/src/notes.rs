use crate::rules::expand_braces;
use crate::types::{DimensionDef, LensConfig};
use anyhow::{Context, Result, bail, ensure};
use heft_core::Resource;
use heft_core::format::{collapse_home, expand_home};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WrittenNote<'a> {
    pub dimension: &'a str,
    pub rule: &'a str,
    pub note: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedNote {
    pub rule: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedNotes {
    pub from: String,
    pub to: String,
    pub notes: Vec<MovedNote>,
    pub marks_without_rules: Vec<String>,
    pub lens_removed: bool,
    pub changed_views: Vec<String>,
}

pub fn check_literal_path(path: &str) -> Result<()> {
    ensure!(
        path.starts_with('/')
            && !path.contains(['*', '?', '[', '{'])
            && !path.split('/').any(|part| matches!(part, "." | ".."))
            && !path.ends_with('/')
            && !path.contains("//"),
        "Use a literal absolute path"
    );
    Ok(())
}

fn note_rule(rule: &str, home: &str) -> String {
    let folder = rule.strip_suffix("/**").unwrap_or(rule);
    let is_literal = !folder.is_empty() && !folder.contains(['*', '?', '[']);
    let rule = if is_literal { folder } else { rule };
    collapse_home(&expand_home(rule, home), home)
}

impl DimensionDef {
    pub fn own_notes(&self, home: &str) -> BTreeMap<String, String> {
        let mut grouped: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for (rule, text) in &self.notes {
            for part in expand_braces(rule) {
                grouped
                    .entry(note_rule(&part, home))
                    .or_default()
                    .insert(text.as_str());
            }
        }
        grouped
            .into_iter()
            .map(|(rule, texts)| (rule, texts.into_iter().collect::<Vec<_>>().join(" · ")))
            .collect()
    }

    fn clear_note(&mut self, path: &str, home: &str) {
        self.notes = std::mem::take(&mut self.notes)
            .into_iter()
            .flat_map(|(rule, note)| {
                let left = Self::rules_without(rule, path, home).into_iter();
                left.map(move |rule| (rule, note.clone()))
            })
            .collect();
    }

    fn add_note(&mut self, rule: String, note: &str) {
        let kept = self.notes.entry(rule).or_default();
        if kept.is_empty() {
            note.clone_into(kept);
        } else if kept != note {
            kept.push_str(" · ");
            kept.push_str(note);
        }
    }
}

impl LensConfig {
    pub fn notes(&self) -> impl Iterator<Item = WrittenNote<'_>> {
        self.dimensions.iter().flat_map(|dim| {
            dim.notes.iter().map(|(rule, note)| WrittenNote {
                dimension: &dim.dimension,
                rule,
                note,
            })
        })
    }

    pub fn notes_inside(&self, folder: &str) -> impl Iterator<Item = WrittenNote<'_>> {
        let inside = format!("{}/", folder.trim_end_matches('/'));
        self.notes()
            .filter(move |written| expand_home(written.rule, &self.home).starts_with(&inside))
    }

    pub fn written_in(&self, dimension: &str) -> Option<&DimensionDef> {
        let shown = self.dimension(dimension)?;
        let source = shown.derive.as_ref().map(|rule| &rule.from);
        source.map_or(Some(shown), |source| self.dimension(source))
    }

    fn position(&self, dimension: &str) -> Result<usize> {
        let known = self.dimension(dimension).map(|dim| &dim.dimension);
        let found = self
            .dimensions
            .iter()
            .position(|dim| Some(&dim.dimension) == known);
        found.with_context(|| {
            let names: Vec<&str> = self
                .dimensions
                .iter()
                .map(|dim| dim.dimension.as_str())
                .collect();
            format!(
                "no dimension \"{dimension}\"; choose from {}",
                names.join(", ")
            )
        })
    }

    fn noted_position(&self, dimension: &str) -> Result<usize> {
        let index = self.position(dimension)?;
        let dim = &self.dimensions[index];
        if let Some(derive) = &dim.derive {
            bail!(
                "{} follows {source}; add the note to {source} instead",
                dim.dimension,
                source = derive.from
            );
        }
        ensure!(
            dim.applies_to(Resource::Disk),
            "{} has no path rules",
            dim.dimension
        );
        Ok(index)
    }

    pub fn set_note(&mut self, dimension: &str, path: &str, note: Option<&str>) -> Result<()> {
        let note = note.map(str::trim);
        ensure!(note != Some(""), "Empty note");
        let index = self.noted_position(dimension)?;
        let dim = &mut self.dimensions[index];
        let expanded = expand_home(path, &self.home);
        let literal = check_literal_path(&expanded);
        let rule = if literal.is_err() && dim.notes.remove(path).is_some() {
            path.to_owned()
        } else {
            literal?;
            dim.clear_note(&expanded, &self.home);
            collapse_home(&expanded, &self.home)
        };
        if let Some(note) = note {
            dim.add_note(rule, note);
        }
        Ok(())
    }

    pub fn remove_dimension(&mut self, index: usize) -> Vec<String> {
        let name = self.dimensions.remove(index).dimension;
        let mut changed = Vec::new();
        for view in &mut self.views {
            let route = &mut view.route;
            if route.arrange.contains(&name) || route.filters.contains_key(&name) {
                route.arrange.retain(|dimension| *dimension != name);
                route.filters.remove(&name);
                changed.push(view.name.clone());
            }
        }
        changed
    }

    pub fn move_marks_to_notes(&mut self, from: &str, to: &str) -> Result<MovedNotes> {
        let source = self.position(from)?;
        let target = self.noted_position(to)?;
        ensure!(source != target, "Choose two different dimensions");
        let from = self.dimensions[source].dimension.clone();
        let to = self.dimensions[target].dimension.clone();
        if let Some(derive) = &self.dimensions[source].derive {
            bail!("{from} follows {}; it has no marks of its own", derive.from);
        }
        let reads_marks = |dim: &&DimensionDef| {
            let derive = dim.derive.as_ref();
            derive.is_some_and(|rule| rule.from == from)
        };
        if let Some(reader) = self.dimensions.iter().find(reads_marks) {
            bail!(
                "{} follows {from}, so its marks must stay",
                reader.dimension
            );
        }
        ensure!(
            self.dimensions[source].policy.highlight_mark.is_none(),
            "{from} decides what cleanup lists, so its marks must stay"
        );
        let mut notes = Vec::new();
        let mut marks_without_rules = BTreeMap::new();
        for (mark, rules) in std::mem::take(&mut self.dimensions[source].marks) {
            if rules.is_empty() {
                marks_without_rules.insert(mark, rules);
                continue;
            }
            for rule in rules.iter().flat_map(|rule| expand_braces(rule)) {
                let rule = note_rule(&rule, &self.home);
                self.dimensions[target].add_note(rule.clone(), &mark);
                notes.push(MovedNote {
                    rule,
                    note: mark.clone(),
                });
            }
        }
        ensure!(!notes.is_empty(), "{from} has no marks to move");
        let left = &mut self.dimensions[source];
        left.marks = marks_without_rules;
        let marks_without_rules = left.marks.keys().cloned().collect();
        let lens_removed = left.marks.is_empty() && left.each.is_empty() && left.notes.is_empty();
        let changed_views = if lens_removed {
            self.remove_dimension(source)
        } else {
            Vec::new()
        };
        Ok(MovedNotes {
            from,
            to,
            notes,
            marks_without_rules,
            lens_removed,
            changed_views,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LensEngine;

    const HOME: &str = "/home/example";
    const RULES: &str = "
home: /home/example
dimensions:
- dimension: Verdict
  policy: {resources: [disk]}
  marks:
    Keep: ['~/backups/**', '~/archive*/**', '~/repos/app']
    Remove: ['~/backups/tmp']
- dimension: Why
  marks:
    Last rollback copy: ['~/backups/**']
    Rebuilt by the package manager: ['**/node_modules', '~/{one,two}/**']
    Old laptop: [/home/example/laptop]
    Second reason: ['~/backups']
- dimension: Follows
  derive: {from: Verdict, map: {Keep: Stay}}
views:
- {name: By why, resource: disk, route: {arrange: [Why, Verdict]}}
- {name: Plain, resource: disk, route: {arrange: [Verdict]}}
";

    fn rules() -> LensConfig {
        serde_yaml_ng::from_str(RULES).unwrap()
    }

    fn at(path: &str) -> String {
        format!("{HOME}/{path}")
    }

    fn note(config: &LensConfig, path: &str) -> Option<String> {
        let engine = LensEngine::new(config.clone()).unwrap();
        engine.notes(&at(path)).remove("Verdict")
    }

    #[test]
    fn a_note_covers_a_folder_until_another_decision_replaces_it() -> Result<()> {
        let mut config = rules();
        config.set_note("verdict", "~/backups", Some(" Last rollback copy "))?;
        config.set_note("Verdict", &at("archive1"), Some("Tax papers"))?;
        for (path, expected) in [
            ("backups", Some("Last rollback copy")),
            ("backups/2019/db", Some("Last rollback copy")),
            ("backups/tmp/x", None),
            ("backups-old", None),
            ("archive1/a/b", Some("Tax papers")),
            ("archive2/a/b", None),
        ] {
            assert_eq!(note(&config, path).as_deref(), expected, "{path}");
        }
        config.set_note("Verdict", "~/repos", Some("Pushed every evening"))?;
        assert_eq!(
            note(&config, "repos/app/src").as_deref(),
            Some("Pushed every evening")
        );
        config.set_note("Verdict", "~/backups/tmp", Some("Copied elsewhere"))?;
        let inside = |path: &str| config.notes_inside(&at(path)).map(|w| w.rule).collect();
        let found: [Vec<&str>; 2] = [inside("backups"), inside("back")];
        assert_eq!(found, [vec!["~/backups/tmp"], vec![]]);
        assert_eq!(
            note(&config, "backups/tmp/x").as_deref(),
            Some("Copied elsewhere")
        );
        config.set_note("Verdict", "~/backups", Some("Changed"))?;
        assert_eq!(note(&config, "backups").as_deref(), Some("Changed"));
        config.set_note("Verdict", "~/backups", None)?;
        assert_eq!(note(&config, "backups/2019"), None);
        assert_eq!(config.dimensions[0].notes.len(), 3);
        Ok(())
    }

    #[test]
    fn a_note_needs_a_plain_path_some_text_and_a_lens_with_its_own_marks() {
        let mut config = rules();
        for (dimension, path, text) in [
            ("Verdict", "~/backups/*", "x"),
            ("Verdict", "backups", "x"),
            ("Verdict", "~/a/../b", "x"),
            ("Verdict", "~/backups", "  "),
            ("Follows", "~/backups", "x"),
            ("Missing", "~/backups", "x"),
        ] {
            let result = config.set_note(dimension, path, Some(text));
            assert!(result.is_err(), "{dimension} {path}");
        }
        assert!(config.dimensions[0].notes.is_empty());
        assert_eq!(
            config.written_in("Follows").unwrap().dimension,
            "Verdict".to_owned()
        );
    }

    #[test]
    fn a_file_without_notes_loads_and_is_written_without_the_field() -> Result<()> {
        let mut config = rules();
        assert!(!serde_yaml_ng::to_string(&config)?.contains("notes"));
        config.set_note("Verdict", "~/backups", Some("Last: \"copy\" #1"))?;
        let saved = serde_yaml_ng::to_string(&config)?;
        let loaded: LensConfig = serde_yaml_ng::from_str(&saved)?;
        assert_eq!(loaded.dimensions[0].notes, config.dimensions[0].notes);
        Ok(())
    }

    #[test]
    fn a_group_written_by_hand_keeps_its_other_notes_when_one_changes() -> Result<()> {
        let mut config = rules();
        let group = ("~/{one,two}/**".to_owned(), "Both".to_owned());
        config.dimensions[0].notes = BTreeMap::from([group]);
        assert_eq!(
            config.dimensions[0]
                .own_notes(HOME)
                .get("~/one")
                .map(String::as_str),
            Some("Both")
        );
        config.set_note("Verdict", "~/one", Some("Mine"))?;
        assert_eq!(note(&config, "one/x").as_deref(), Some("Mine"));
        assert_eq!(note(&config, "two/x").as_deref(), Some("Both"));
        Ok(())
    }

    #[test]
    fn moving_marks_keeps_every_text_on_every_path_it_covered() -> Result<()> {
        let mut config = rules();
        config.set_note("Verdict", "~/laptop", Some("Already noted"))?;
        let moved = config.move_marks_to_notes("why", "verdict")?;
        assert!(moved.lens_removed);
        assert_eq!(moved.changed_views, ["By why"]);
        assert_eq!(config.views[0].route.arrange, ["Verdict"]);
        assert!(config.dimension("Why").is_none());
        for (path, texts) in [
            ("backups/db", &["Last rollback copy", "Second reason"][..]),
            ("x/node_modules/y", &["Rebuilt by the package manager"]),
            ("one/x", &["Rebuilt by the package manager"]),
            ("two", &["Rebuilt by the package manager"]),
            ("laptop", &["Already noted", "Old laptop"]),
        ] {
            let found = note(&config, path).unwrap_or_default();
            for text in texts {
                assert!(found.contains(text), "{path}: {found}");
            }
        }
        let texts: BTreeSet<&str> = moved.notes.iter().map(|m| m.note.as_str()).collect();
        config.set_note("Verdict", "**/node_modules", Some("Reinstalled"))?;
        assert_eq!(
            note(&config, "x/node_modules").as_deref(),
            Some("Reinstalled")
        );
        config.set_note("Verdict", "**/node_modules", None)?;
        assert_eq!(note(&config, "x/node_modules"), None);
        let before = rules();
        assert_eq!(texts, before.dimension("Why").unwrap().known_marks());
        Ok(())
    }

    #[test]
    fn moving_leaves_what_has_no_path_and_refuses_marks_others_need() -> Result<()> {
        let mut config = rules();
        let why = &mut config.dimensions[1];
        why.marks.insert("Nowhere yet".into(), Vec::new());
        let moved = config.move_marks_to_notes("Why", "Verdict")?;
        assert_eq!(moved.marks_without_rules, ["Nowhere yet"]);
        assert!(!moved.lens_removed && moved.changed_views.is_empty());
        let left = config.dimension("Why").unwrap();
        assert!(left.known_marks().contains("Nowhere yet"));
        assert!(config.move_marks_to_notes("Why", "Verdict").is_err());

        for (from, to) in [
            ("Verdict", "Why"),
            ("Follows", "Verdict"),
            ("Why", "Follows"),
            ("Why", "Why"),
            ("Missing", "Verdict"),
        ] {
            assert!(rules().move_marks_to_notes(from, to).is_err(), "{from}");
        }
        let mut config = rules();
        config.dimensions[1].policy.highlight_mark = Some("Old laptop".into());
        assert!(config.move_marks_to_notes("Why", "Verdict").is_err());
        Ok(())
    }
}

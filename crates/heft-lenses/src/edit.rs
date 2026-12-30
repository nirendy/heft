use crate::types::{DeriveRule, DimensionDef, LensConfig, LensRoute};
use heft_core::Resource;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LensEdit {
    Rename(String),
    Ask(String),
    UseFor(Resource, bool),
    Follow(Option<String>),
    AddMark(String),
    RenameMark {
        mark: String,
        name: String,
    },
    AddRule {
        mark: String,
        rule: String,
    },
    ChangeRule {
        mark: String,
        rule: String,
        to: Option<String>,
    },
    AddEach(String),
    ChangeEach {
        rule: String,
        to: Option<String>,
    },
    Link {
        source: String,
        mark: Option<String>,
    },
}

fn swap(rules: &mut Vec<String>, rule: &str, to: Option<String>) {
    let Some(at) = rules.iter().position(|known| known == rule) else {
        return;
    };
    rules.remove(at);
    if let Some(to) = to.filter(|to| !rules.contains(to)) {
        rules.insert(at, to);
    }
}

fn rename(name: &mut String, from: &str, to: &str) {
    if name == from {
        to.clone_into(name);
    }
}

fn rename_key<V>(map: &mut BTreeMap<String, V>, from: &str, to: &str) {
    if let Some(value) = map.remove(from) {
        map.insert(to.to_owned(), value);
    }
}

impl LensRoute {
    pub fn rename_lens(&mut self, from: &str, to: &str) {
        for lens in &mut self.arrange {
            rename(lens, from, to);
        }
        rename_key(&mut self.filters, from, to);
    }

    pub fn rename_mark(&mut self, lens: &str, from: &str, to: &str) {
        if let Some(Some(mark)) = self.filters.get_mut(lens) {
            rename(mark, from, to);
        }
    }
}

impl DimensionDef {
    fn keep_marks(&mut self, change: impl FnOnce(&mut Self)) {
        let known: Vec<String> = self.known_marks().into_iter().map(str::to_owned).collect();
        change(self);
        for mark in known {
            if !self.known_marks().contains(mark.as_str()) {
                self.marks.insert(mark, Vec::new());
            }
        }
    }

    fn change(&mut self, edit: LensEdit) {
        match edit {
            LensEdit::Ask(question) => self.policy.question = question,
            LensEdit::UseFor(resource, is_used) => {
                let used = |known: &Resource| {
                    if *known == resource {
                        is_used
                    } else {
                        self.applies_to(*known)
                    }
                };
                self.policy.resources = Resource::ALL.into_iter().filter(used).collect();
            }
            LensEdit::Follow(source) => {
                let derive = source.map(|from| DeriveRule {
                    from,
                    map: BTreeMap::new(),
                });
                self.keep_marks(|dim| dim.derive = derive);
            }
            LensEdit::AddMark(mark) => {
                self.marks.entry(mark).or_default();
            }
            LensEdit::AddEach(rule) => {
                if !self.each.contains(&rule) {
                    self.each.push(rule);
                }
            }
            LensEdit::ChangeEach { rule, to } => swap(&mut self.each, &rule, to),
            LensEdit::Link { source, mark } => {
                self.keep_marks(|dim| dim.follow(&source, mark));
            }
            LensEdit::Rename(_)
            | LensEdit::RenameMark { .. }
            | LensEdit::AddRule { .. }
            | LensEdit::ChangeRule { .. } => {}
        }
    }
}

impl LensEdit {
    pub fn is_blank(&self) -> bool {
        match self {
            Self::Rename(text) | Self::AddMark(text) | Self::AddEach(text) => text.is_empty(),
            Self::RenameMark { name: text, .. }
            | Self::AddRule { rule: text, .. }
            | Self::ChangeRule { to: Some(text), .. }
            | Self::ChangeEach { to: Some(text), .. } => text.is_empty(),
            _ => false,
        }
    }
}

impl LensConfig {
    pub fn edit(&mut self, lens: &str, edit: LensEdit) {
        match edit {
            LensEdit::Rename(name) => self.rename_lens(lens, &name),
            LensEdit::RenameMark { mark, name } => self.rename_mark(lens, &mark, &name),
            LensEdit::AddRule { mark, rule } => {
                self.set_mark(lens, &mark, &[], &[rule]);
            }
            LensEdit::ChangeRule { mark, rule, to } => {
                self.change_rule(lens, &mark, &rule, to);
            }
            edit => {
                let mut lenses = self.dimensions.iter_mut();
                if let Some(dim) = lenses.find(|dim| dim.dimension == lens) {
                    dim.change(edit);
                }
            }
        }
    }

    pub fn is_name_taken(&self, lens: &str, edit: &LensEdit) -> bool {
        match edit {
            LensEdit::Rename(name) => {
                let mut others = self.dimensions.iter().filter(|dim| dim.dimension != lens);
                others.any(|dim| dim.dimension.eq_ignore_ascii_case(name))
            }
            LensEdit::AddMark(name) => self.is_mark(lens, name),
            LensEdit::RenameMark { mark, name } => {
                let mut links = self.dimensions.iter().filter_map(|dim| dim.derive.as_ref());
                let is_linked = links.any(|rule| rule.from == lens && rule.map.contains_key(name));
                mark != name && (is_linked || self.is_mark(lens, name))
            }
            _ => false,
        }
    }

    fn is_mark(&self, lens: &str, name: &str) -> bool {
        self.dimension(lens)
            .is_some_and(|dim| dim.known_marks().contains(name))
    }

    pub fn is_used(&self, lens: &str, resource: Resource) -> bool {
        let mut known = self.dimensions.iter();
        let lens = known.find(|known| known.dimension == lens);
        lens.filter(|lens| lens.applies_to(resource))
            .is_some_and(|lens| {
                let source = lens.derive.as_ref();
                source.is_none_or(|rule| self.is_used(&rule.from, resource))
            })
    }

    pub fn followers<'a>(&'a self, lens: &'a str) -> Vec<&'a str> {
        let mut found = vec![lens];
        let mut next = 0;
        while let Some(&from) = found.get(next) {
            for known in &self.dimensions {
                let follows = known.derive.as_ref().is_some_and(|rule| rule.from == from);
                if follows && !found.contains(&known.dimension.as_str()) {
                    found.push(&known.dimension);
                }
            }
            next += 1;
        }
        found.split_off(1)
    }

    fn rules_mut(&mut self, lens: &str, mark: &str) -> Option<&mut Vec<String>> {
        let mut lenses = self.dimensions.iter_mut();
        let dim = lenses.find(|dim| dim.dimension == lens)?;
        dim.marks.get_mut(mark)
    }

    fn change_rule(&mut self, lens: &str, mark: &str, rule: &str, to: Option<String>) {
        let Some(rules) = self.rules_mut(lens, mark) else {
            return;
        };
        let Some(at) = rules.iter().position(|known| known == rule) else {
            return;
        };
        rules.remove(at);
        if let Some(to) = to
            && self.set_mark(lens, mark, &[], &[to])
            && let Some(rules) = self.rules_mut(lens, mark)
            && let Some(added) = rules.pop()
        {
            rules.insert(at.min(rules.len()), added);
        }
    }

    fn rename_lens(&mut self, from: &str, to: &str) {
        for dim in &mut self.dimensions {
            rename(&mut dim.dimension, from, to);
            if let Some(derive) = &mut dim.derive {
                rename(&mut derive.from, from, to);
            }
        }
        for view in &mut self.views {
            view.route.rename_lens(from, to);
        }
    }

    fn rename_mark(&mut self, lens: &str, from: &str, to: &str) {
        for dim in &mut self.dimensions {
            let is_lens = dim.dimension == lens;
            if is_lens {
                rename_key(&mut dim.marks, from, to);
                if let Some(mark) = &mut dim.policy.highlight_mark {
                    rename(mark, from, to);
                }
            }
            if let Some(derive) = &mut dim.derive {
                if is_lens {
                    for mark in derive.map.values_mut() {
                        rename(mark, from, to);
                    }
                }
                if derive.from == lens {
                    rename_key(&mut derive.map, from, to);
                }
            }
        }
        for view in &mut self.views {
            view.route.rename_mark(lens, from, to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_cannot_take_a_name_that_a_follower_already_links() {
        let config = crate::starter_config("/home/example");
        let links = &config.dimension("Activity").unwrap().derive;
        let links = &links.as_ref().unwrap().map;
        let written = &config.dimension("Tool").unwrap().marks;
        let name = links.keys().find(|name| !written.contains_key(*name));
        let edit = LensEdit::RenameMark {
            mark: "Rust".to_owned(),
            name: name.unwrap().clone(),
        };
        assert!(config.is_name_taken("Tool", &edit));
    }
}

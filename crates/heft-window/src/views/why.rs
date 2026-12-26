use egui::{RichText, Ui};
use heft_application::explain::{Explanation, Subject};
use heft_core::Resource;
use heft_core::format::{collapse_home, format_bytes};
use heft_lenses::{Evidence, LensExplainRow, PassedOver, ProcessReach, Reach, RuleKind, RuleMatch};
use heft_ui::{Theme, note_label, tr, with_alpha};
use std::collections::BTreeSet;

const MOST_NAMES: usize = 4;

pub struct Why {
    pub explanation: Explanation,
    pub other_hosts: Vec<(String, Reach)>,
}

fn place(rule: &RuleMatch, home: &str) -> String {
    let kind = match rule.kind {
        RuleKind::Place => tr!(rule_exact_place),
        RuleKind::NameInFolder => tr!(rule_name_in_folder),
        RuleKind::Pattern => tr!(rule_pattern),
        RuleKind::Name => tr!(rule_name),
        RuleKind::NameStart => tr!(rule_name_start),
        RuleKind::EachFolder => tr!(rule_each_folder),
    };
    let at = collapse_home(&rule.at, home);
    match &rule.found_by {
        Evidence::Path => format!(tr!(found_at_fmt), kind = kind, at = at),
        Evidence::Program => format!(tr!(found_program_fmt), kind = kind, at = at),
        Evidence::WorkingFolder => format!(tr!(found_working_folder_fmt), kind = kind, at = at),
        Evidence::ProcessName => format!(tr!(found_process_name_fmt), kind = kind, at = at),
        Evidence::Parent { pid, name } => {
            format!(
                tr!(found_parent_fmt),
                kind = kind,
                at = at,
                name = name,
                pid = pid
            )
        }
    }
}

fn loss(why: &PassedOver) -> String {
    match why {
        PassedOver::OtherHost { host } => format!(tr!(lost_other_host_fmt), host = host),
        PassedOver::FollowsLens { lens } => format!(tr!(lost_follows_fmt), lens = lens),
        PassedOver::LaterEvidence => tr!(lost_later_evidence).to_owned(),
        PassedOver::FartherFolder => tr!(lost_farther).to_owned(),
        PassedOver::BroaderKind => tr!(lost_broader).to_owned(),
        PassedOver::EveryHost => tr!(lost_every_host).to_owned(),
        PassedOver::ShorterPattern => tr!(lost_shorter).to_owned(),
        PassedOver::LaterInOrder => tr!(lost_order).to_owned(),
    }
}

fn faint(ui: &mut Ui, text: impl Into<String>, theme: &Theme) {
    ui.label(RichText::new(text).size(10.5).color(theme.text_faint));
}

fn rule_line(ui: &mut Ui, rule: &RuleMatch, theme: &Theme) {
    let text = format!("{}: {}", rule.mark, rule.rule);
    let color = if rule.decides() {
        theme.text
    } else {
        theme.text_dim
    };
    ui.label(RichText::new(text).monospace().size(10.5).color(color));
}

pub fn rule_story(ui: &mut Ui, row: &LensExplainRow, home: &str, theme: &Theme) {
    let source = row.derived_from.as_deref();
    let follows = source.filter(|_| row.mark.is_some() && !row.rules.iter().any(|r| r.decides()));
    if let Some(source) = follows {
        faint(ui, format!(tr!(mark_follows_fmt), lens = source), theme);
    }
    for rule in row.rules.iter().filter(|rule| rule.decides()) {
        rule_line(ui, rule, theme);
        faint(ui, place(rule, home), theme);
    }
    if let Some(text) = &row.note {
        note_label(ui, text, theme);
        let deciding = row.rules.iter().find(|rule| rule.decides());
        let elsewhere = row.note_at.as_ref();
        if let Some(at) = elsewhere.filter(|at| deciding.is_none_or(|rule| rule.at != **at)) {
            let at = collapse_home(at, home);
            faint(ui, format!(tr!(note_from_fmt), path = at), theme);
        }
    }
    let lost: Vec<&RuleMatch> = row.rules.iter().filter(|rule| !rule.decides()).collect();
    if lost.is_empty() {
        return;
    }
    let title = format!(tr!(rules_passed_over_fmt), count = lost.len());
    egui::CollapsingHeader::new(RichText::new(title).size(11.0).color(theme.text_dim))
        .id_salt(("rules_passed_over", &row.dimension))
        .show(ui, |ui| {
            for rule in lost {
                rule_line(ui, rule, theme);
                faint(ui, place(rule, home), theme);
                let reason = rule.passed_over.as_ref().map(loss).unwrap_or_default();
                ui.label(RichText::new(reason).size(10.5).color(theme.warn));
                if let Some(text) = &rule.note {
                    note_label(ui, text, theme);
                }
                ui.add_space(3.0);
            }
        });
}

fn processes(found: &[ProcessReach]) -> Option<String> {
    let names: BTreeSet<&str> = found.iter().map(|p| p.name.as_str()).collect();
    let shown: Vec<&str> = names.iter().take(MOST_NAMES).copied().collect();
    let more = if names.len() > MOST_NAMES { "…" } else { "" };
    (!found.is_empty()).then(|| {
        format!(
            tr!(reach_processes_fmt),
            count = found.len(),
            names = shown.join(", ") + more
        )
    })
}

fn amounts(reach: &Reach) -> Vec<String> {
    let files = reach.files.as_ref().filter(|files| files.count > 0);
    let covered = files.map(|files| {
        let bytes = format_bytes(files.bytes);
        format!(tr!(reach_files_fmt), bytes = bytes, count = files.count)
    });
    let kept = reach.files.as_ref().filter(|files| files.kept_count > 0);
    let kept =
        kept.map(|files| format!(tr!(reach_kept_fmt), bytes = format_bytes(files.kept_bytes)));
    [covered, kept, processes(&reach.processes)]
        .into_iter()
        .flatten()
        .collect()
}

impl Why {
    pub fn show(&self, ui: &mut Ui, shows_note: bool, theme: &Theme) {
        for row in &self.explanation.lenses {
            let mut row = row.clone();
            row.note.take_if(|_| !shows_note);
            if self.explanation.lenses.len() > 1 {
                let mark = row.mark.as_deref().unwrap_or(tr!(unmarked));
                let title = format!("{}: {mark}", row.dimension);
                ui.label(RichText::new(title).size(11.5).color(theme.text_dim));
            }
            if row.mark.is_none() && row.rules.is_empty() {
                faint(ui, tr!(no_rule_matches), theme);
            }
            rule_story(ui, &row, &self.explanation.home, theme);
        }
    }

    pub fn show_reach(&self, ui: &mut Ui, only_here: bool, theme: &Theme) {
        for reach in &self.explanation.corrections {
            let resources: Vec<&str> = reach.resources.iter().map(|r| r.label()).collect();
            let resources = resources.join(", ");
            let scope = if only_here {
                let host = self.explanation.host.name();
                format!(tr!(reach_one_host_fmt), resources = resources, host = host)
            } else {
                format!(tr!(reach_every_host_fmt), resources = resources)
            };
            let lenses = reach.followers.join(", ");
            let follow = format!(tr!(reach_followers_fmt), lenses = lenses);
            let parts = [Some(scope), (!lenses.is_empty()).then_some(follow)];
            let parts: Vec<String> = parts.into_iter().flatten().collect();
            faint(ui, parts.join("  ·  "), theme);
            let is_path = matches!(self.explanation.subject, Subject::Path(_));
            if is_path && reach.files.is_none() && reach.resources.contains(&Resource::Disk) {
                faint(ui, tr!(reach_needs_scan), theme);
            }
            for line in amounts(reach) {
                ui.label(RichText::new(line).size(11.0).color(theme.warn));
            }
        }
        for (label, reach) in self.other_hosts.iter().filter(|_| !only_here) {
            let found = amounts(reach).join(" ");
            let line = format!(tr!(reach_on_host_fmt), host = label, found = found);
            ui.label(RichText::new(line).size(11.0).color(theme.warn));
        }
    }

    pub fn offer_parent(&self, ui: &mut Ui, theme: &Theme) -> Option<String> {
        let offers = self.explanation.parent_marks.iter();
        let rows = &self.explanation.lenses;
        let mut chosen = None;
        for offer in offers {
            let row = rows.iter().find(|row| row.dimension == offer.dimension);
            let Some(parent) = row.and_then(|row| row.parent_mark.as_ref()) else {
                continue;
            };
            let text = format!(
                tr!(parent_has_mark_fmt),
                name = parent.name,
                pid = parent.pid,
                mark = parent.mark
            );
            ui.label(RichText::new(text).size(11.0).color(theme.text));
            let button = format!(tr!(follow_parent_fmt), lens = offer.dimension);
            let button = egui::Button::new(RichText::new(button).color(theme.text))
                .fill(with_alpha(theme.accent, 0.3));
            let button = ui.add(button).on_hover_text(tr!(from_parent_hint));
            if button.clicked() {
                chosen = Some(offer.dimension.clone());
            }
            if let Some(more) = processes(&offer.processes) {
                faint(ui, more, theme);
            }
        }
        chosen
    }
}

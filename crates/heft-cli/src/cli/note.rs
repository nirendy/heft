use super::super::operator::rules;
use super::super::output::emit;
use super::Reached;
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};
use heft_application::explain::Answer;
use heft_core::format::expand_home;
use heft_lenses::{
    LensConfig, LensEngine, RuleScope, WrittenNote, check_literal_path, default_lens_config_path,
};
use heft_remote::HubClient;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

#[derive(Args, Debug)]
pub(super) struct Note {
    #[arg(long, global = true, value_name = "FILE", help = "Use this lens file")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    action: NoteAction,
}

#[derive(Subcommand, Debug)]
enum NoteAction {
    #[command(about = "Show the marks and notes that apply to one path, and notes inside it")]
    Show {
        path: String,
        #[arg(
            long,
            help = "Show it on another host, with the rules saved on this machine"
        )]
        host: Option<String>,
    },
    #[command(about = "List every note with the mark it explains")]
    List,
    #[command(about = "Preview a note on one path; --apply saves it")]
    Set {
        path: String,
        #[arg(help = "The dimension that holds the decision, e.g. Decision")]
        dimension: String,
        text: String,
        #[arg(long, value_name = "HOST", help = "Write the note for one host")]
        only_on: Option<String>,
        #[arg(long)]
        apply: bool,
    },
    #[command(about = "Preview removing the note on one path; --apply saves it")]
    Clear {
        path: String,
        dimension: String,
        #[arg(long, value_name = "HOST", help = "Remove only the note for this host")]
        only_on: Option<String>,
        #[arg(long)]
        apply: bool,
    },
    #[command(
        about = "Preview turning every mark of one dimension into a note on another; --apply keeps a copy of the old file"
    )]
    Move {
        #[arg(help = "The dimension whose marks are explanations")]
        from: String,
        #[arg(help = "The dimension that holds the decisions")]
        to: String,
        #[arg(long)]
        apply: bool,
    },
}

struct Change<'a> {
    path: &'a str,
    dimension: &'a str,
    note: Option<&'a str>,
    only_on: Option<&'a str>,
    apply: bool,
}

impl Note {
    pub(super) fn run(self, hub: Option<&HubClient>, json: bool) -> Result<()> {
        ensure!(
            hub.is_none() || self.config.is_none(),
            "--config is local only"
        );
        let file = self.config.unwrap_or_else(default_lens_config_path);
        let read = || match hub {
            Some(hub) => {
                let mut shared: Value = hub.get("/v1/lenses", None, &[])?;
                LensEngine::new(serde_json::from_value(shared["config"].take())?)
            }
            None => rules(&file),
        };
        match self.action {
            NoteAction::Show { path, host } => {
                let own = read()?;
                show(&lenses_there(&own, hub, host.as_deref())?, &path, json)
            }
            NoteAction::List => {
                let engine = read()?;
                emit(
                    &json!({"notes": rows(&engine, engine.config().notes())}),
                    json,
                )
            }
            NoteAction::Set {
                path,
                dimension,
                text,
                only_on,
                apply,
            } => {
                let change = Change {
                    path: &path,
                    dimension: &dimension,
                    note: Some(&text),
                    only_on: only_on.as_deref(),
                    apply,
                };
                change.run(hub, &read()?, &file, json)
            }
            NoteAction::Clear {
                path,
                dimension,
                only_on,
                apply,
            } => {
                let change = Change {
                    path: &path,
                    dimension: &dimension,
                    note: None,
                    only_on: only_on.as_deref(),
                    apply,
                };
                change.run(hub, &read()?, &file, json)
            }
            NoteAction::Move { from, to, apply } => {
                ensure!(hub.is_none(), "Move notes on the machine that runs the hub");
                move_marks(&file, &from, &to, apply, json)
            }
        }
    }
}

fn read_file(file: &PathBuf) -> Result<Vec<u8>> {
    fs::read(file).context("create the rules first with `heft lenses`")
}

fn absolute(config: &LensConfig, path: &str) -> Result<String> {
    let path = expand_home(path, &config.home);
    check_literal_path(&path)?;
    Ok(path)
}

fn rows<'a>(engine: &LensEngine, notes: impl Iterator<Item = WrittenNote<'a>>) -> Vec<Value> {
    notes
        .map(|written| {
            let mark = engine.mark_of(&written);
            json!({
                "dimension": written.dimension, "path": written.rule,
                "mark": mark, "note": written.note
            })
        })
        .collect()
}

fn lenses_there(
    own: &LensEngine,
    hub: Option<&HubClient>,
    host: Option<&str>,
) -> Result<LensEngine> {
    let Some(name) = host else {
        return Ok(own.clone());
    };
    match hub {
        Some(hub) => {
            let answer = hub.get("/v1/explain", Some(name), &[("target", "~")])?;
            let Answer::Explained(there) = answer else {
                bail!("the hub did not find the home folder of {name}");
            };
            own.at(&there.host, &there.home)
        }
        None => Reached::new(name)?.lenses(own),
    }
}

fn show(engine: &LensEngine, path: &str, json: bool) -> Result<()> {
    let config = engine.config();
    let path = absolute(config, path)?;
    let marks: Vec<Value> = engine
        .explain_path(&path)
        .into_iter()
        .filter(|row| row.mark.is_some() || row.note.is_some())
        .map(|row| {
            json!({
                "dimension": row.dimension, "mark": row.mark, "set_at": row.set_at,
                "note": row.note, "note_at": row.note_at
            })
        })
        .collect();
    let inside = rows(engine, engine.notes_inside(&path));
    let mut shown = json!({"path": path, "marks": marks});
    if !inside.is_empty() {
        shown["notes_inside"] = json!(inside);
    }
    emit(&shown, json)
}

impl Change<'_> {
    fn run(
        &self,
        hub: Option<&HubClient>,
        before: &LensEngine,
        file: &PathBuf,
        json: bool,
    ) -> Result<()> {
        let before = &lenses_there(before, hub, self.only_on)?;
        let after = match hub {
            Some(hub) => {
                let request = json!({
                    "dim": self.dimension, "path": self.path, "note": self.note,
                    "only_on": self.only_on, "apply": self.apply
                });
                let saved: LensConfig = hub.post("/v1/note", request)?;
                LensEngine::new(saved)?.at(before.host(), &before.config().home)?
            }
            None => self.write(before, file)?,
        };
        let dimension = after.config().dimension(self.dimension);
        let dimension = &dimension.context("Unknown dimension")?.dimension;
        let literal = absolute(after.config(), self.path);
        let is_literal = literal.is_ok();
        let path = literal.unwrap_or_else(|_| self.path.to_owned());
        let note = |engine: &LensEngine| {
            if is_literal {
                return engine.notes(&path).remove(dimension);
            }
            let dim = engine.config().dimension(dimension)?;
            dim.notes.get(self.path).cloned()
        };
        let mark = after.classify_path(&path).remove(dimension);
        let is_for_others = is_literal && after.note_is_for_others(dimension, &path);
        let is_unmarked = is_literal && mark.is_none();
        emit(
            &json!({
                "path": path, "dimension": dimension, "mark": mark,
                "before": note(before), "after": note(&after),
                "saved": self.apply
            }),
            json,
        )?;
        if !json && !self.apply {
            out!("help: add --apply to save this");
        }
        if !json && is_for_others && self.note.is_some() {
            out!(
                "help: a rule for {name} decides this mark, so the note is not shown here; add --only-on {name}",
                name = after.host().name()
            );
        }
        if !json && is_unmarked && self.note.is_some() {
            out!(
                "help: no {dimension} mark here yet; add one with `heft tag PATH {dimension} MARK`"
            );
        }
        Ok(())
    }

    fn write(&self, before: &LensEngine, file: &PathBuf) -> Result<LensEngine> {
        let original = read_file(file)?;
        let mut config = LensEngine::from_yaml(&original)?.into_config();
        let scope = match self.only_on {
            Some(_) => RuleScope::ThisHost,
            None => RuleScope::EveryHost,
        };
        let place = before.place(self.path);
        config.set_note_on(self.dimension, &place, scope, self.note)?;
        let updated = LensEngine::new(config)?;
        if self.apply {
            heft_lenses::save_if_unchanged(file, updated.config(), Some(&original))?;
        }
        updated.at(before.host(), &before.config().home)
    }
}

fn move_marks(file: &PathBuf, from: &str, to: &str, apply: bool, json: bool) -> Result<()> {
    let original = read_file(file)?;
    let mut config = LensEngine::from_yaml(&original)?.into_config();
    let moved = config.move_marks_to_notes(from, to)?;
    let engine = LensEngine::new(config)?;
    let copy = if apply {
        Some(heft_lenses::save_keeping_a_copy(
            file,
            engine.config(),
            &original,
        )?)
    } else {
        None
    };
    let notes: Vec<Value> = moved
        .notes
        .iter()
        .map(|note| {
            let mark = engine.mark_of(&WrittenNote {
                dimension: &moved.to,
                rule: &note.rule,
                note: &note.note,
            });
            json!({"path": note.rule, "mark": mark, "note": note.note})
        })
        .collect();
    emit(
        &json!({
            "from": moved.from, "to": moved.to, "saved": apply, "notes": notes,
            "marks_without_a_path": moved.marks_without_rules,
            "lens_removed": moved.lens_removed, "changed_views": moved.changed_views,
            "old_file": copy
        }),
        json,
    )?;
    if !json && !apply {
        out!("help: add --apply to move these; the old file is kept next to the new one");
    }
    Ok(())
}

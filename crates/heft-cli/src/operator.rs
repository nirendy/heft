use super::output::emit;
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use heft_core::Resource;
use heft_core::{
    action::{Action, ActionReport, RemovalMode},
    safety::SafetyVerdict,
    tree::FileIdentity,
};
use heft_lenses::{
    LensEngine, RuleScope, Seen, check_literal_path, default_lens_config_path, starter_config,
};
use heft_scanner::{ScanOptions, ScanProgress, execute, scan_disk};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};

#[derive(Args, Debug)]
pub(super) struct Review {
    #[arg(required_unless_present = "snapshot", conflicts_with = "snapshot")]
    root: Option<PathBuf>,
    #[arg(long)]
    snapshot: Option<String>,
    #[arg(
        long,
        help = "Surface conflicts and the largest unexplained groups by dimension"
    )]
    setup: bool,
    #[arg(long, requires = "snapshot")]
    store_dir: Option<PathBuf>,
    #[arg(long, default_value_t = 5)]
    top: usize,
    #[arg(
        long,
        requires = "root",
        help = "Preview one exact, safe cleanup candidate under your home; add --apply BYTES --identity TOKEN from the preview to move it to Trash"
    )]
    trash: Option<PathBuf>,
    #[arg(long, requires_all = ["trash", "identity"], value_name = "BYTES")]
    apply: Option<u64>,
    #[arg(long, conflicts_with_all = ["trash", "setup"], help="List the largest individual files by allocated bytes, with Lens marks and modification time; not a cleanup recommendation")]
    files: bool,
    #[arg(
        long,
        requires = "files",
        value_name = "DAYS",
        help = "Only list files last modified at least DAYS ago; this does not measure use"
    )]
    unmodified_for: Option<u32>,
    #[arg(long, conflicts_with_all=["trash","setup","files"], requires_all=["to","identity"], help="Copy one file from --files to a named destination and verify its bytes; never remove the original")]
    archive: Option<PathBuf>,
    #[arg(
        long,
        requires = "archive",
        help = "Named destination in Storage settings on this host"
    )]
    to: Option<String>,
    #[arg(long, value_name = "TOKEN", help = "Identity token from the preview")]
    identity: Option<String>,
    #[arg(long)]
    config: Option<PathBuf>,
}

fn home() -> Result<PathBuf> {
    dirs::home_dir().context("No home directory")
}

fn text(path: &Path) -> Result<&str> {
    path.to_str().context("Expected a UTF-8 path")
}

pub(super) fn rules(path: &Path) -> Result<LensEngine> {
    let home = home()?;
    let home = text(&home)?;
    if path.try_exists()? {
        LensEngine::load_or_default(path, home)
    } else {
        ensure!(
            path == default_lens_config_path(),
            "Custom Lens file not found"
        );
        LensEngine::new(starter_config(home))
    }
}

impl Review {
    pub(super) fn run(self, json: bool) -> Result<()> {
        ensure!(
            self.identity.is_none() || self.apply.is_some() || self.archive.is_some(),
            "Identity requires --apply or --archive"
        );
        let engine = rules(&self.config.unwrap_or_else(default_lens_config_path))?;
        let progress = Arc::new(ScanProgress::default());
        let tree = if let Some(id) = &self.snapshot {
            let saved = super::cli::open_store(self.store_dir.as_deref())?.load(id)?;
            ensure!(
                !(self.setup || self.files || self.archive.is_some())
                    || saved.meta.host_id == heft_core::HostId::LOCAL,
                "Review on the original host"
            );
            saved.disk.context("Snapshot has no disk data")?
        } else {
            let root = self.root.context("Missing scan root")?.canonicalize()?;
            scan_disk(&root, &ScanOptions::default(), progress.clone())?
        };
        if self.setup {
            let audit = engine.audit_disk(&tree);
            let mut questions = Vec::new();
            for d in &engine.config().dimensions {
                if d.derive.is_some() || d.policy.manual || !d.applies_to(Resource::Disk) {
                    continue;
                }
                if let Some(c) = audit.dimensions.iter().find(|c| c.dimension == d.dimension) {
                    for gap in c.top_gaps.iter().take(self.top) {
                        questions.push(json!({"dimension":d.dimension,"question":d.policy.question,"gap":gap,"covered_bytes":c.covered_bytes,"examples":c.mark_totals.iter().filter_map(|(mark,_,_)|mark.as_ref()).take(3).collect::<Vec<_>>() }));
                    }
                }
            }
            questions.sort_by_key(|q| std::cmp::Reverse(q["gap"]["bytes"].as_u64()));
            questions.truncate(self.top);
            emit(
                &json!({"snapshot":self.snapshot,"root":tree.root_path,"total_bytes":audit.total_bytes,"conflicts":audit.conflicts,"questions":questions}),
                json,
            )?;
            return Ok(());
        }
        let unreadable = progress.unreadable.load(Ordering::Relaxed);
        let home = home()?;
        if self.files || self.archive.is_some() {
            let destinations = heft_config::destinations::destinations()?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_secs() as i64;
            let cutoff = self
                .unmodified_for
                .map(|days| now - i64::from(days) * 86400);
            let mut files = tree.nodes.iter().filter(|n| {
                n.kind == heft_core::tree::NodeKind::File
                    && cutoff.is_none_or(|limit| n.mtime > 0 && n.mtime <= limit)
                    && n.allocated_size > 0
            });
            if let Some(path) = self.archive {
                let expected = parse_identity(self.identity.as_deref())?;
                ensure!(
                    path.starts_with(&home)
                        && files.any(|n| n.identity == Some(expected)
                            && Path::new(&tree.full_path(n.id)) == path),
                    "Not a matching file under home; review again"
                );
                let dest = heft_config::destinations::resolve(
                    &destinations,
                    self.to.as_deref().context("Missing destination")?,
                )?;
                let target = crate::archive::copy(dest, &path, expected)?;
                emit(
                    &json!({"source":path,"verified_copy":target,"source_retained":true}),
                    json,
                )?;
                return Ok(());
            }
            let mut ranked: Vec<_> = files.collect();
            ranked.sort_by_key(|n| std::cmp::Reverse(n.allocated_size));
            let items: Vec<_> = ranked
                .into_iter()
                .take(self.top)
                .map(|n| {
                    let path = tree.full_path(n.id);
                    let notes = engine.notes(&path);
                    let private = n
                        .identity
                        .and_then(|id| heft_scanner::private_bytes(Path::new(&path), id));
                    with_notes(notes, json!({
                        "path":path, "identity":n.identity.map(|id| id.to_string()), "modified_at_unix":(n.mtime > 0).then_some(n.mtime),
                        "allocated_bytes":n.allocated_size, "private_bytes":private,
                        "marks":engine.classify_path(&path)
                    }))
                })
                .collect();
            emit(
                &json!({"root":tree.root_path,"files":items,"destinations":destinations,"snapshot":self.snapshot,"unreadable":self.snapshot.is_none().then_some(unreadable)}),
                json,
            )?;
            return Ok(());
        }
        let mut findings = engine.find_cleanable(&tree);
        findings.sort_by_key(|item| item.safety != SafetyVerdict::Safe);
        if let Some(path) = self.trash {
            ensure!(self.snapshot.is_none(), "Need a live scan");
            let name = text(&path)?;
            let item = findings
                .iter()
                .find(|f| f.path == name)
                .context("Not an exact cleanup candidate in this scan")?;
            ensure!(
                item.safety == SafetyVerdict::Safe
                    && path.starts_with(&home)
                    && path.canonicalize()? == path,
                "Refusing unsafe, foreign or linked path"
            );
            let identity = tree.identity_at(name).context("No live target identity")?;
            if let Some(bytes) = self.apply {
                let approved = parse_identity(self.identity.as_deref())?;
                ensure!(identity == approved, "Candidate changed; preview again");
                ensure!(bytes == item.bytes, "Size changed; preview again");
                return trash(&path, bytes, identity, json);
            }
            emit(
                &json!({"identity":identity.to_string(), "preview": item, "marks":engine.classify_path(&item.path)}),
                json,
            )?;
            return Ok(());
        }
        let dimensions: Vec<_> = engine
            .config()
            .dimensions
            .iter()
            .filter(|d| !d.policy.manual && d.applies_to(Resource::Disk))
            .map(|d| &d.dimension)
            .collect();
        let mut children = tree.children(tree.root);
        children.sort_by_key(|&id| std::cmp::Reverse(tree.get(id).allocated_size));
        let gaps: Vec<_> = children
            .into_iter()
            .filter_map(|id| {
                let node = tree.get(id);
                let path = tree.full_path(id);
                let marks = engine.classify_path(&path);
                let missing: Vec<_> = dimensions
                    .iter()
                    .copied()
                    .filter(|name| !marks.contains_key(*name))
                    .collect();
                (!missing.is_empty())
                    .then(|| json!({"path":path,"bytes":node.allocated_size,"missing":missing}))
            })
            .take(self.top)
            .collect();
        let candidates: Vec<_> = findings
            .iter()
            .take(self.top)
            .map(|f| {
                let marks = engine.classify_path(&f.path);
                with_notes(
                    f.notes.clone(),
                    json!({
                        "path": f.path, "bytes": f.bytes, "category": f.category,
                        "safety": f.safety, "marks": marks
                    }),
                )
            })
            .collect();
        emit(
            &json!({
                "root": tree.root_path, "snapshot": self.snapshot, "bytes": tree.total_bytes(),
                "unreadable": self.snapshot.is_none().then_some(unreadable),
                "child_gaps": gaps, "candidates": candidates
            }),
            json,
        )?;
        Ok(())
    }
}

fn with_notes(notes: BTreeMap<String, String>, mut row: Value) -> Value {
    if !notes.is_empty() {
        row["notes"] = json!(notes);
    }
    row
}

fn parse_identity(token: Option<&str>) -> Result<FileIdentity> {
    let token = token.context("Missing identity")?;
    token
        .parse()
        .ok()
        .or_else(|| serde_json::from_str(token).ok())
        .context("Unreadable identity; copy it from the preview")
}

fn trash(path: &Path, bytes: u64, identity: FileIdentity, json: bool) -> Result<()> {
    if path.is_dir() {
        let progress = Arc::new(ScanProgress::default());
        let current = scan_disk(path, &ScanOptions::default(), progress.clone())?;
        ensure!(
            progress.unreadable.load(Ordering::Relaxed) == 0 && current.total_bytes() == bytes,
            "Candidate unreadable or changed; preview again"
        );
    }
    ensure!(path.canonicalize()? == path, "Path changed");
    let report = execute(Action::Remove {
        targets: vec![heft_core::action::RemovalTarget {
            path: text(path)?.to_owned(),
            identity,
        }],
        mode: RemovalMode::Trash,
    })
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    emit(&serde_json::to_value(&report)?, json)?;
    ensure!(
        matches!(report, ActionReport::Removal {ref failures,..} if failures.is_empty())
            && !path.try_exists()?,
        "Trash not verified"
    );
    Ok(())
}

#[derive(Args, Debug)]
pub(super) struct Tag {
    path: PathBuf,
    dimension: String,
    #[arg(required_unless_present = "clear", conflicts_with = "clear")]
    mark: Option<String>,
    #[arg(
        long,
        help = "Remove only this path's explicit rule, not files or shared globs"
    )]
    clear: bool,
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(
        long,
        value_name = "HOST",
        help = "Limit the rule to one host, as named by `heft explain --host`; this machine is `local`"
    )]
    only_on: Option<String>,
    #[arg(long)]
    apply: bool,
}

impl Tag {
    pub(super) fn send(&self, hub: &heft_remote::HubClient) -> Result<serde_json::Value> {
        ensure!(self.config.is_none(), "--config is local only");
        hub.post("/v1/tag",json!({"dim":self.dimension,"path":text(&self.path)?,"value":self.mark,"only_on":self.only_on,"apply":self.apply}))
    }

    pub(super) fn run(self, json: bool) -> Result<()> {
        let file = self.config.unwrap_or_else(default_lens_config_path);
        let original =
            fs::read(&file).with_context(|| "create the rules first with `heft lenses`")?;
        let own = LensEngine::from_yaml(&original)?;
        let on = self.only_on.as_deref().map(super::cli::Reached::new);
        let on = on.transpose()?;
        let engine = match &on {
            Some(host) => host.lenses(&own)?,
            None => own.clone(),
        };
        let path = text(&self.path)?;
        check_literal_path(path)?;
        let before = engine.classify_path(path);
        let mut config = own.into_config();
        let known = config.dimension(&self.dimension).with_context(|| {
            let names: Vec<&str> = config
                .dimensions
                .iter()
                .map(|d| d.dimension.as_str())
                .collect();
            format!(
                "no dimension \"{}\"; choose from {}",
                self.dimension,
                names.join(", ")
            )
        })?;
        let dimension = known.dimension.clone();
        if let Some(derive) = &known.derive {
            let marks: Vec<&str> = config
                .dimension(&derive.from)
                .map(|source| source.known_marks().into_iter().collect())
                .unwrap_or_default();
            bail!(
                "{dimension} follows {source}; tag {source} instead, e.g. {}",
                marks.join(", "),
                source = derive.from
            );
        }
        ensure!(
            known.applies_to(Resource::Disk),
            "{dimension} has no path rules"
        );
        let place = engine.place(path);
        let scope = match &on {
            Some(_) => RuleScope::ThisHost,
            None => RuleScope::EveryHost,
        };
        let dim = config.dimension_mut(&dimension)?;
        match &self.mark {
            Some(mark) => {
                ensure!(!mark.trim().is_empty(), "Empty mark");
                dim.set_place(&place, scope, mark);
            }
            None => dim.clear_place(&place, scope),
        }
        let saved = LensEngine::new(config)?;
        let updated = saved.at(engine.host(), &engine.config().home)?;
        let after = updated.classify_path(path);
        let notes = updated.notes(path);
        if let Some(mark) = &self.mark {
            ensure!(after.get(&dimension) == Some(mark), "Rule did not resolve");
        }
        let processes = match &on {
            Some(host) => host.processes(),
            None => super::cli::Reached::new("local")?.processes(),
        };
        let seen = Seen {
            tree: None,
            processes: &processes.unwrap_or_default(),
        };
        let reach = engine.reach(&dimension, &place, scope, seen)?;
        if self.apply {
            heft_lenses::save_if_unchanged(&file, saved.config(), Some(&original))?;
            let saved = rules(&file)?.at(engine.host(), &engine.config().home)?;
            ensure!(saved.classify_path(path) == after, "Saved marks differ");
        }
        if json {
            return emit(
                &with_notes(
                    notes,
                    json!({"path":path,"before":before,"after":after,"saved":self.apply,"reach":reach}),
                ),
                json,
            );
        }
        let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
        let changes: Vec<_> = names
            .into_iter()
            .filter(|name| before.get(*name) != after.get(*name))
            .map(|name| json!({"dimension":name,"before":before.get(name),"after":after.get(name)}))
            .collect();
        emit(
            &with_notes(
                notes,
                json!({"path":path,"saved":self.apply,"changes":changes}),
            ),
            json,
        )?;
        let home = &engine.config().home;
        out!("reach: {}", super::cli::describe_reach(&reach, home));
        if on.is_some() && updated.note_is_for_others(&dimension, path) {
            out!(
                "help: the note here explains the mark for every host; add one with `heft note set {path} {dimension} TEXT --only-on {}`",
                engine.host().name()
            );
        }
        if !self.apply {
            out!("help: add --apply to save this rule");
        }
        Ok(())
    }
}

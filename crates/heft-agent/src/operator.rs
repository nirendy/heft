use anyhow::{Context, Result, ensure};
use clap::Args;
use heft_core::{
    action::{Action, ActionReport, RemovalMode},
    cleanable::detect_cleanables,
    format::expand_home,
    safety::SafetyVerdict,
};
use heft_lenses::{LensEngine, ResourceKind, default_lens_config_path, starter_config};
use heft_scanner::{ScanOptions, ScanProgress, execute, scan_disk};
use serde_json::json;
use std::{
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
        requires = "snapshot",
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
        help = "Preview one exact, safe cleanup candidate under your home; add --apply BYTES --identity JSON from the preview to move it to Trash"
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
    #[arg(long, value_name = "JSON")]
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
    pub(super) fn run(self) -> Result<()> {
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
                if d.derive.is_some()
                    || d.policy.manual
                    || !(d.policy.resources.is_empty()
                        || d.policy.resources.contains(&ResourceKind::Disk))
                {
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
            println!(
                "{}",
                json!({"snapshot":self.snapshot,"root":tree.root_path,"total_bytes":audit.total_bytes,"conflicts":audit.conflicts,"questions":questions})
            );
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
                let expected =
                    serde_json::from_str(self.identity.as_deref().context("Missing identity")?)?;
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
                println!(
                    "{}",
                    json!({"source":path,"verified_copy":target,"source_retained":true})
                );
                return Ok(());
            }
            let mut ranked: Vec<_> = files.collect();
            ranked.sort_by_key(|n| std::cmp::Reverse(n.allocated_size));
            let items: Vec<_> = ranked
                .into_iter()
                .take(self.top)
                .map(|n| {
                    let path = tree.full_path(n.id);
                    let private = n
                        .identity
                        .and_then(|id| heft_scanner::private_bytes(Path::new(&path), id));
                    json!({
                        "path":path, "identity":n.identity, "modified_at_unix":(n.mtime > 0).then_some(n.mtime),
                        "allocated_bytes":n.allocated_size, "private_bytes":private,
                        "marks":engine.classify_path(&path)
                    })
                })
                .collect();
            println!(
                "{}",
                json!({"root":tree.root_path,"files":items,"destinations":destinations,"snapshot":self.snapshot,"unreadable":self.snapshot.is_none().then_some(unreadable)})
            );
            return Ok(());
        }
        let findings = detect_cleanables(&tree, Some(text(&home)?));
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
                let approved: heft_core::tree::FileIdentity = serde_json::from_str(
                    self.identity
                        .as_deref()
                        .context("Missing preview identity")?,
                )?;
                ensure!(identity == approved, "Candidate changed; preview again");
                ensure!(bytes == item.bytes, "Size changed; preview again");
                return trash(&path, bytes, identity);
            }
            println!(
                "{}",
                json!({"identity":identity, "preview": item, "marks":engine.classify_path(&item.path)})
            );
            return Ok(());
        }
        let dimensions: Vec<_> = engine
            .config()
            .dimensions
            .iter()
            .filter(|d| {
                !d.policy.manual
                    && (d.policy.resources.is_empty()
                        || d.policy.resources.contains(&ResourceKind::Disk))
            })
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
                json!({
                    "path": f.path, "bytes": f.bytes, "category": f.category,
                    "safety": f.safety, "marks": engine.classify_path(&f.path)
                })
            })
            .collect();
        println!(
            "{}",
            json!({
                "root": tree.root_path, "snapshot": self.snapshot, "bytes": tree.total_bytes(),
                "unreadable": self.snapshot.is_none().then_some(unreadable),
                "child_gaps": gaps, "candidates": candidates
            })
        );
        Ok(())
    }
}

fn trash(path: &Path, bytes: u64, identity: heft_core::tree::FileIdentity) -> Result<()> {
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
    println!("{}", serde_json::to_string(&report)?);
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
    #[arg(long)]
    apply: bool,
}

impl Tag {
    pub(super) fn send(&self, hub: &heft_remote::HubClient) -> Result<serde_json::Value> {
        ensure!(self.config.is_none(), "--config is local only");
        hub.post("/v1/tag",json!({"dim":self.dimension,"path":text(&self.path)?,"value":self.mark,"apply":self.apply}))
    }

    pub(super) fn run(self) -> Result<()> {
        let file = self.config.unwrap_or_else(default_lens_config_path);
        let original =
            fs::read(&file).with_context(|| "Initialize rules with `heft-agent lenses` first")?;
        let engine = rules(&file)?;
        let path = text(&self.path)?;
        ensure!(
            self.path.is_absolute()
                && !path.contains(['*', '?', '[', '{'])
                && !path.split('/').any(|s| matches!(s, "." | ".."))
                && !path.ends_with('/')
                && !path.contains("//"),
            "Use a literal absolute path"
        );
        let before = engine.classify_path(path);
        let mut config = engine.into_config();
        let dim = config
            .dimensions
            .iter_mut()
            .find(|d| d.dimension == self.dimension)
            .context("Unknown dimension; run lenses")?;
        ensure!(
            dim.derive.is_none()
                && (dim.policy.resources.is_empty()
                    || dim.policy.resources.contains(&ResourceKind::Disk)),
            "Choose a non-derived disk dimension"
        );
        for patterns in dim.marks.values_mut() {
            patterns.retain(|raw| {
                expand_home(raw.strip_suffix("/**").unwrap_or(raw), &config.home) != path
            });
        }
        if let Some(mark) = &self.mark {
            ensure!(!mark.trim().is_empty(), "Empty mark");
            dim.marks
                .entry(mark.clone())
                .or_default()
                .push(path.to_owned());
        }
        let updated = LensEngine::new(config)?;
        let after = updated.classify_path(path);
        if let Some(mark) = self.mark {
            ensure!(
                after.get(&self.dimension) == Some(&mark),
                "Rule did not resolve"
            );
        }
        if self.apply {
            ensure!(fs::read(&file)? == original, "Rules changed; retry");
            updated.save(&file)?;
            ensure!(
                rules(&file)?.classify_path(path) == after,
                "Saved marks differ"
            );
        }
        println!(
            "{}",
            json!({"path":path,"before":before,"after":after,"saved":self.apply})
        );
        Ok(())
    }
}

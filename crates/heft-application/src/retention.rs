use heft_core::Resource;
use heft_lenses::LensEngine;
use heft_scanner::visit_children_and_collect_link_targets;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io;
use std::path::Path;

pub struct VersionPreview {
    entries: Vec<Entry>,
    latest: Option<[u64; 3]>,
}

pub struct VersionRow<'a> {
    pub name: &'a str,
    pub highest: bool,
    decision: VersionDecision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionDecision {
    Latest,
    Pinned,
    Protected,
    Uncertain,
    Candidate,
}

impl VersionPreview {
    pub fn read_local(folder: &Path, lenses: &LensEngine) -> io::Result<Self> {
        let mut entries = Vec::new();
        let mut prefixes = BTreeSet::new();
        let linked = visit_children_and_collect_link_targets(folder, |raw, kind| {
            let version = raw.to_str().filter(|_| kind.is_dir()).and_then(version);
            let name = raw
                .into_string()
                .unwrap_or_else(|raw| raw.to_string_lossy().into_owned());
            if version.is_some() {
                prefixes.insert(name.starts_with('v'));
            }
            let protected =
                version.is_some() && protected(lenses, &folder.join(&name).to_string_lossy());
            entries.push(Entry {
                name,
                version,
                protected,
            });
        })?;
        for entry in &mut entries {
            entry.protected |= linked.contains(OsStr::new(&entry.name));
        }
        entries.sort_by(|a, b| b.version.cmp(&a.version).then_with(|| a.name.cmp(&b.name)));
        let latest = if prefixes.len() == 1 {
            entries.first().and_then(|r| r.version)
        } else {
            None
        };
        Ok(Self { entries, latest })
    }

    pub fn comparable(&self) -> bool {
        self.latest.is_some()
    }

    pub fn rows(&self) -> impl Iterator<Item = VersionRow<'_>> {
        self.entries.iter().map(|entry| VersionRow {
            name: &entry.name,
            highest: self.latest.is_some() && self.latest == entry.version,
            decision: match (entry.version, self.latest) {
                _ if entry.protected => VersionDecision::Protected,
                (Some(v), Some(latest)) if v < latest => VersionDecision::Candidate,
                (Some(_), Some(_)) => VersionDecision::Latest,
                _ => VersionDecision::Uncertain,
            },
        })
    }
}

impl VersionRow<'_> {
    pub fn decision(&self, pins: &BTreeSet<String>) -> VersionDecision {
        if pins.contains(self.name) {
            VersionDecision::Pinned
        } else {
            self.decision
        }
    }
}

struct Entry {
    name: String,
    version: Option<[u64; 3]>,
    protected: bool,
}

fn version(name: &str) -> Option<[u64; 3]> {
    let mut parts = name.strip_prefix('v').unwrap_or(name).split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let part = parts.next()?;
        if (part.starts_with('0') && part.len() > 1) || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *n = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

fn protected(lenses: &LensEngine, path: &str) -> bool {
    if lenses.path_safety(path).is_protected() {
        return true;
    }
    let marks = lenses.classify_path(path);
    lenses.config().dimensions_for(Resource::Disk).any(|dim| {
        if dim.names_path(path, &lenses.config().home) {
            return true;
        }
        let Some(mark) = marks.get(&dim.dimension) else {
            return false;
        };
        match &dim.policy.highlight_mark {
            Some(candidate) => mark != candidate && !(dim.derive.is_some() && mark == "Review"),
            None => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_lenses::starter_config;
    use std::fs;

    fn engine(home: &Path) -> LensEngine {
        LensEngine::new(starter_config(home.to_str().unwrap())).unwrap()
    }

    fn decisions(
        preview: &VersionPreview,
        pins: &BTreeSet<String>,
    ) -> Vec<(String, VersionDecision)> {
        preview
            .rows()
            .map(|r| (r.name.to_owned(), r.decision(pins)))
            .collect()
    }

    #[test]
    fn numeric_order_pins_and_scope_survive_a_new_release() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let folder = home.join(".t3/runtime/versions");
        for name in ["0.1.9", "0.1.13", "0.1.14", "0.1.15"] {
            fs::create_dir_all(folder.join(name)).unwrap();
        }
        fs::create_dir(home.join("0.1.18")).unwrap();
        fs::create_dir(folder.join("0.1.9/9.9.9")).unwrap();
        let pins = BTreeSet::from(["0.1.13".to_string()]);
        let lenses = engine(&home);
        let preview = VersionPreview::read_local(&folder, &lenses).unwrap();
        assert_eq!(
            decisions(&preview, &pins),
            [
                ("0.1.15".into(), VersionDecision::Latest),
                ("0.1.14".into(), VersionDecision::Candidate),
                ("0.1.13".into(), VersionDecision::Pinned),
                ("0.1.9".into(), VersionDecision::Candidate),
            ]
        );
        fs::create_dir(folder.join("0.2.0")).unwrap();
        let updated = VersionPreview::read_local(&folder, &lenses).unwrap();
        let rows = decisions(&updated, &pins);
        assert_eq!(rows[0].1, VersionDecision::Latest);
        assert_eq!(rows[1].1, VersionDecision::Candidate);
        assert_eq!(rows[3].1, VersionDecision::Pinned);
        assert!(folder.join("0.1.9/9.9.9").is_dir());
    }

    #[test]
    fn only_unambiguous_release_directories_are_comparable() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let folder = home.join("versions");
        for name in [
            "v1.0.0",
            "v2.0.0",
            "v1.0",
            "v01.2.3",
            "v3.0.0-beta",
            "v2.0.0+local",
            "current",
            "v18446744073709551616.0.0",
        ] {
            fs::create_dir_all(folder.join(name)).unwrap();
        }
        fs::write(folder.join("v9.0.0"), b"keep").unwrap();
        let lenses = engine(&home);
        let pins = BTreeSet::new();
        let preview = VersionPreview::read_local(&folder, &lenses).unwrap();
        let rows = decisions(&preview, &pins);
        assert_eq!(rows[0], ("v2.0.0".into(), VersionDecision::Latest));
        assert_eq!(rows[1], ("v1.0.0".into(), VersionDecision::Candidate));
        assert!(
            rows[2..]
                .iter()
                .all(|(_, d)| *d == VersionDecision::Uncertain)
        );
        fs::create_dir(folder.join("2.0.0")).unwrap();
        let mixed = VersionPreview::read_local(&folder, &lenses).unwrap();
        assert!(!mixed.comparable());
        assert!(
            decisions(&mixed, &pins)
                .iter()
                .all(|(_, d)| *d == VersionDecision::Uncertain)
        );
    }

    #[test]
    fn explicit_keep_overrides_a_derived_cleanup_mark() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let folder = home.join(".cache/versions");
        for name in ["1.0.0", "1.1.0", "1.2.0"] {
            fs::create_dir_all(folder.join(name)).unwrap();
        }
        let mut config = starter_config(home.to_str().unwrap());
        let care = config
            .dimensions
            .iter_mut()
            .find(|d| d.dimension == "Care")
            .unwrap();
        care.marks.insert(
            "Important".into(),
            vec!["~/.cache/versions/1.0.0/**".into()],
        );
        let lenses = LensEngine::new(config).unwrap();
        let preview = VersionPreview::read_local(&folder, &lenses).unwrap();
        let rows = decisions(&preview, &BTreeSet::new());
        assert_eq!(rows[1].1, VersionDecision::Candidate);
        assert_eq!(rows[2].1, VersionDecision::Protected);
    }

    #[cfg(unix)]
    #[test]
    fn lens_keeps_and_local_links_override_age() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let folder = home.join("versions");
        for name in ["1.0.0", "1.1.0", "1.2.0"] {
            fs::create_dir_all(folder.join(name)).unwrap();
        }
        fs::create_dir(folder.join("1.1.0/bin")).unwrap();
        symlink("../versions/1.1.0/bin", folder.join("current")).unwrap();
        symlink(&folder, home.join("alias")).unwrap();
        symlink(&home, folder.join("9.9.9")).unwrap();
        let mut config = starter_config(home.to_str().unwrap());
        let material = config
            .dimensions
            .iter_mut()
            .find(|d| d.dimension == "Material")
            .unwrap();
        material
            .marks
            .insert("Documents".into(), vec!["~/versions/1.0.0/**".into()]);
        let lenses = LensEngine::new(config).unwrap();
        let preview = VersionPreview::read_local(&folder, &lenses).unwrap();
        let rows = decisions(&preview, &BTreeSet::new());
        assert_eq!(rows[0].1, VersionDecision::Latest);
        assert_eq!(rows[1].1, VersionDecision::Protected);
        assert_eq!(rows[2].1, VersionDecision::Protected);
        assert!(
            rows[3..]
                .iter()
                .all(|(_, d)| *d == VersionDecision::Uncertain)
        );
        assert!(VersionPreview::read_local(&home.join("alias"), &lenses).is_err());
    }
}

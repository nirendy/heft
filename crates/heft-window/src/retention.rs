use heft_core::Resource;
use heft_lenses::LensEngine;
use std::collections::BTreeSet;
use std::path::Path;
use std::{fs, io};

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Latest,
    Pinned,
    Protected,
    Uncertain,
    Candidate,
}

pub struct VersionRow {
    pub name: String,
    version: Option<[u64; 3]>,
    protected: bool,
}

pub struct Preview {
    pub rows: Vec<VersionRow>,
    latest: Option<[u64; 3]>,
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

impl Preview {
    pub fn read(folder: &Path, lenses: &LensEngine) -> io::Result<Self> {
        if folder.canonicalize()?.as_os_str() != folder.as_os_str() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut rows = Vec::new();
        let mut prefixes = BTreeSet::new();
        let mut linked = BTreeSet::new();
        for item in fs::read_dir(folder)? {
            let item = item?;
            let kind = item.file_type()?;
            let path = item.path();
            if kind.is_symlink() {
                let resolved = path.canonicalize()?;
                if let Ok(relative) = resolved.strip_prefix(folder)
                    && let Some(child) = relative.iter().next()
                {
                    linked.insert(folder.join(child));
                }
            }
            let raw = item.file_name();
            let name = raw.to_string_lossy().into_owned();
            let version = raw.to_str().filter(|_| kind.is_dir()).and_then(version);
            if version.is_some() {
                prefixes.insert(name.starts_with('v'));
            }
            let protected = version.is_some() && protected(lenses, &path.to_string_lossy());
            rows.push(VersionRow {
                name,
                version,
                protected,
            });
        }
        for row in &mut rows {
            row.protected |= linked.contains(&folder.join(&row.name));
        }
        rows.sort_by(|a, b| b.version.cmp(&a.version).then_with(|| a.name.cmp(&b.name)));
        let latest = if prefixes.len() == 1 {
            rows.first().and_then(|r| r.version)
        } else {
            None
        };
        Ok(Self { rows, latest })
    }

    pub fn comparable(&self) -> bool {
        self.latest.is_some()
    }

    pub fn highest(&self, row: &VersionRow) -> bool {
        self.latest.is_some() && self.latest == row.version
    }

    pub fn decision(&self, row: &VersionRow, pins: &BTreeSet<String>) -> Decision {
        if pins.contains(&row.name) {
            return Decision::Pinned;
        }
        if row.protected {
            return Decision::Protected;
        }
        match (row.version, self.latest) {
            (Some(v), Some(latest)) if v < latest => Decision::Candidate,
            (Some(_), Some(_)) => Decision::Latest,
            _ => Decision::Uncertain,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_lenses::starter_config;

    fn engine(home: &Path) -> LensEngine {
        LensEngine::new(starter_config(home.to_str().unwrap())).unwrap()
    }

    fn decisions(preview: &Preview, pins: &BTreeSet<String>) -> Vec<(String, Decision)> {
        preview
            .rows
            .iter()
            .map(|r| (r.name.clone(), preview.decision(r, pins)))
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
        let preview = Preview::read(&folder, &lenses).unwrap();
        assert_eq!(
            decisions(&preview, &pins),
            [
                ("0.1.15".into(), Decision::Latest),
                ("0.1.14".into(), Decision::Candidate),
                ("0.1.13".into(), Decision::Pinned),
                ("0.1.9".into(), Decision::Candidate),
            ]
        );
        fs::create_dir(folder.join("0.2.0")).unwrap();
        let updated = Preview::read(&folder, &lenses).unwrap();
        let rows = decisions(&updated, &pins);
        assert_eq!(rows[0].1, Decision::Latest);
        assert_eq!(rows[1].1, Decision::Candidate);
        assert_eq!(rows[3].1, Decision::Pinned);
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
        let preview = Preview::read(&folder, &lenses).unwrap();
        let rows = decisions(&preview, &pins);
        assert_eq!(rows[0], ("v2.0.0".into(), Decision::Latest));
        assert_eq!(rows[1], ("v1.0.0".into(), Decision::Candidate));
        assert!(rows[2..].iter().all(|(_, d)| *d == Decision::Uncertain));
        fs::create_dir(folder.join("2.0.0")).unwrap();
        let mixed = Preview::read(&folder, &lenses).unwrap();
        assert!(!mixed.comparable());
        assert!(
            decisions(&mixed, &pins)
                .iter()
                .all(|(_, d)| *d == Decision::Uncertain)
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
        let preview = Preview::read(&folder, &lenses).unwrap();
        let rows = decisions(&preview, &BTreeSet::new());
        assert_eq!(rows[1].1, Decision::Candidate);
        assert_eq!(rows[2].1, Decision::Protected);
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
        let preview = Preview::read(&folder, &lenses).unwrap();
        let rows = decisions(&preview, &BTreeSet::new());
        assert_eq!(rows[0].1, Decision::Latest);
        assert_eq!(rows[1].1, Decision::Protected);
        assert_eq!(rows[2].1, Decision::Protected);
        assert!(rows[3..].iter().all(|(_, d)| *d == Decision::Uncertain));
        assert!(Preview::read(&home.join("alias"), &lenses).is_err());
    }
}

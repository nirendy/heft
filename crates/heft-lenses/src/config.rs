use crate::starter::starter_config;
use crate::types::LensConfig;
use anyhow::{Result, ensure};
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

pub fn default_lens_config_path() -> PathBuf {
    heft_config::directory().join("lenses").join("config.yaml")
}

pub fn load_or_create_config(path: &Path, home: &str) -> Result<LensConfig> {
    parse_config(&read_or_create(path, home)?)
}

pub(crate) fn parse_config(bytes: &[u8]) -> Result<LensConfig> {
    let mut cfg: LensConfig = serde_yaml_ng::from_slice(bytes)?;
    cfg.cover_new_resources();
    Ok(cfg)
}

pub fn read_or_create(path: &Path, home: &str) -> Result<Vec<u8>> {
    if path.try_exists()? {
        return Ok(fs::read(path)?);
    }
    let _lock = lock(path)?;
    if !path.try_exists()? {
        heft_config::save(path, &starter_config(home))?;
    }
    Ok(fs::read(path)?)
}

fn lock(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_added_extension("lock"))?;
    file.try_lock()?;
    Ok(file)
}

pub fn save_if_unchanged(
    path: &Path,
    config: &LensConfig,
    expected: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let bytes = serde_yaml_ng::to_string(config)?.into_bytes();
    let _lock = lock(path)?;
    let unchanged = match expected {
        Some(previous) => fs::read(path)? == previous,
        None => !path.try_exists()?,
    };
    ensure!(
        unchanged,
        "Rules changed on disk. Review the changes before saving."
    );
    heft_config::save_bytes(path, &bytes)?;
    Ok(bytes)
}

pub fn save_keeping_a_copy(path: &Path, config: &LensConfig, expected: &[u8]) -> Result<PathBuf> {
    let copy = keep_copy(path, expected)?;
    if let Err(err) = save_if_unchanged(path, config, Some(expected)) {
        let _ = fs::remove_file(&copy);
        return Err(err);
    }
    Ok(copy)
}

fn keep_copy(path: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let permissions = fs::metadata(path)?.permissions();
    let mut number = 1;
    loop {
        let copy = path.with_added_extension(format!("before-move-{number}"));
        match File::create_new(&copy) {
            Ok(mut file) => {
                file.set_permissions(permissions)?;
                file.write_all(bytes)?;
                file.sync_all()?;
                return Ok(copy);
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => number += 1,
            Err(err) => return Err(err.into()),
        }
    }
}

pub fn save_config(path: &Path, config: &LensConfig) -> Result<()> {
    let _lock = lock(path)?;
    heft_config::save(path, config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_writer_with_the_current_revision_can_replace_the_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("lenses.yaml");
        let first = read_or_create(&path, "/first")?;
        let cfg = starter_config("/second");
        let held = lock(&path)?;
        assert!(save_if_unchanged(&path, &cfg, Some(&first)).is_err());
        assert_eq!(fs::read(&path)?, first);
        drop(held);
        let second = save_if_unchanged(&path, &cfg, Some(&first))?;
        assert!(save_if_unchanged(&path, &cfg, None).is_err());
        assert!(save_if_unchanged(&path, &cfg, Some(&first)).is_err());
        assert_eq!(fs::read(&path)?, second);
        Ok(())
    }

    #[test]
    fn a_kept_copy_is_exact_and_never_replaces_an_earlier_one() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("lenses.yaml");
        let mut original = read_or_create(&path, "/first")?;
        original.extend(b"# written by hand\n");
        fs::write(&path, &original)?;
        let cfg = starter_config("/second");
        let first = save_keeping_a_copy(&path, &cfg, &original)?;
        assert_eq!(fs::read(&first)?, original);
        assert!(save_keeping_a_copy(&path, &cfg, &original).is_err());
        let second = fs::read(&path)?;
        let copy = save_keeping_a_copy(&path, &starter_config("/third"), &second)?;
        assert_ne!(copy, first);
        assert_eq!((fs::read(copy)?, fs::read(first)?), (second, original));
        assert_eq!(fs::read_dir(dir.path())?.count(), 4);
        Ok(())
    }

    #[test]
    fn test_yaml_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        let cfg = starter_config("/Users/example");
        save_config(&path, &cfg).unwrap();
        let loaded = load_or_create_config(&path, "/Users/example").unwrap();
        assert_eq!(loaded.dimensions.len(), cfg.dimensions.len());
        assert_eq!(loaded.views.len(), cfg.views.len());
    }

    #[test]
    fn rules_written_before_network_cover_it_once() {
        use heft_core::Resource;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        let old = "home: /Users/example\ndimensions:\n\
                   - dimension: Tool\n  policy: {resources: [disk, cpu, memory]}\n\
                   - dimension: Material\n  policy: {resources: [disk]}\n";
        std::fs::write(&path, old).unwrap();
        let mut loaded = load_or_create_config(&path, "/Users/example").unwrap();
        let applies = |config: &LensConfig| {
            let covers = |dim: &crate::DimensionDef| dim.applies_to(Resource::Network);
            config.dimensions.iter().map(covers).collect::<Vec<_>>()
        };
        assert_eq!(applies(&loaded), [true, false]);
        loaded.dimensions[0].policy.resources = vec![Resource::Cpu];
        save_config(&path, &loaded).unwrap();
        let kept = load_or_create_config(&path, "/Users/example").unwrap();
        assert_eq!(applies(&kept), [false, false]);
    }
}

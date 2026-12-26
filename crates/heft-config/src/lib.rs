pub mod destinations;
use anyhow::Result;
use serde::Serialize;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub fn directory() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from(".config"))
        .join("heft")
}

pub fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    save_bytes(path, serde_yaml_ng::to_string(value)?.as_bytes())
}

pub fn save_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut staged = NamedTempFile::new_in(parent)?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    staged.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_serialization_preserves_previous_value() -> Result<()> {
        struct Broken;
        impl Serialize for Broken {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                Err(serde::ser::Error::custom("invalid value"))
            }
        }
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("nested/settings.yaml");
        save(&file, &42)?;
        assert!(save(&file, &Broken).is_err());
        assert_eq!(fs::read_to_string(file)?.trim(), "42");
        Ok(())
    }
}

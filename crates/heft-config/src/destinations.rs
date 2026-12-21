use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Adapter {
    #[default]
    Volume,
    Rclone,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Destination {
    pub name: String,
    pub adapter: Adapter,
    pub location: String,
}

impl Destination {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.name.trim().is_empty()
                && self.name.trim() == self.name
                && !self.name.starts_with('-'),
            "Choose a destination name"
        );
        let location = &self.location;
        ensure!(!location.chars().any(char::is_control), "Invalid location");
        match self.adapter {
            Adapter::Volume => ensure!(
                Path::new(location).is_absolute(),
                "Expected an absolute directory on another volume"
            ),
            Adapter::Rclone => {
                let (remote, folder) =
                    location.split_once(':').context("Expected remote:folder")?;
                ensure!(
                    remote.len() > 1
                        && !remote.starts_with('-')
                        && remote
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                        && !folder.contains([':', '\\'])
                        && folder.split('/').all(|p| !matches!(p, "" | "." | "..")),
                    "Use a configured rclone remote:folder, without credentials"
                );
            }
        }
        Ok(())
    }
}

#[derive(Default, Deserialize)]
struct Storage {
    #[serde(default)]
    archive_destinations: Vec<Destination>,
}

pub fn settings_path() -> std::path::PathBuf {
    crate::directory().join("settings.yaml")
}

pub fn destinations() -> Result<Vec<Destination>> {
    let path = settings_path();
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    Ok(serde_yaml_ng::from_str::<Storage>(&fs::read_to_string(path)?)?.archive_destinations)
}

pub fn resolve<'a>(all: &'a [Destination], name: &str) -> Result<&'a Destination> {
    let mut matches = all.iter().filter(|d| d.name == name);
    let selected = matches
        .next()
        .context("Unknown archive destination; configure one in Storage settings")?;
    ensure!(
        matches.next().is_none(),
        "Duplicate archive destination name"
    );
    selected.validate()?;
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_and_explicit() {
        assert!(
            serde_yaml_ng::from_str::<Storage>("theme: Obsidian")
                .unwrap()
                .archive_destinations
                .is_empty()
        );
        let mut d = Destination {
            name: "cloud".into(),
            adapter: Adapter::Rclone,
            location: "my-drive:Heft/backups".into(),
        };
        assert!(resolve(std::slice::from_ref(&d), "cloud").is_ok());
        assert!(resolve(&[d.clone(), d.clone()], "cloud").is_err());
        for bad in [
            "--flag:dir",
            ":local:/tmp",
            "a:b",
            "drive:../x",
            "drive:",
            "drive,token=x:dir",
            "/tmp",
        ] {
            d.location = bad.into();
            assert!(d.validate().is_err());
        }
    }
}

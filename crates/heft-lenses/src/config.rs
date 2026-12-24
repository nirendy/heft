use crate::starter::starter_config;
use crate::types::LensConfig;
use anyhow::Result;
use std::path::{Path, PathBuf};

pub fn default_lens_config_path() -> PathBuf {
    heft_config::directory().join("lenses").join("config.yaml")
}

pub fn load_or_create_config(path: &Path, home: &str) -> Result<LensConfig> {
    if path.exists() {
        let text = std::fs::read_to_string(path)?;
        let cfg: LensConfig = serde_yaml_ng::from_str(&text)?;
        return Ok(cfg);
    }
    let cfg = starter_config(home);
    save_config(path, &cfg)?;
    Ok(cfg)
}

pub fn save_config(path: &Path, config: &LensConfig) -> Result<()> {
    heft_config::save(path, config)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}

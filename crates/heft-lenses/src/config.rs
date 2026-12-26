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
        let mut cfg: LensConfig = serde_yaml_ng::from_str(&text)?;
        cfg.cover_new_resources();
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

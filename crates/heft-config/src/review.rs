use serde::Deserialize;
use std::{fs, path::Path};
pub fn enabled() -> bool {
    review_enabled_at(&crate::destinations::settings_path())
}

fn review_enabled_at(path: &Path) -> bool {
    #[derive(Deserialize)]
    struct Settings {
        experimental_agent_review: bool,
    }
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_yaml_ng::from_str::<Settings>(&s).ok())
        .is_some_and(|s| s.experimental_agent_review)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_opt_in_allows_reporting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.yaml");
        assert!(!review_enabled_at(&path));
        for (settings, enabled) in [
            ("theme: Obsidian", false),
            ("theme: Obsidian\nexperimental_agent_review: true", true),
            ("experimental_agent_review: false", false),
            ("experimental_agent_review: [", false),
        ] {
            fs::write(&path, settings).unwrap();
            assert_eq!(review_enabled_at(&path), enabled);
        }
    }
}

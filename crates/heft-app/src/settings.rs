use crate::state::{DiskViewMode, ResourceTab};
use anyhow::Result;
use heft_core::format::expand_home;
use heft_lenses::default_lens_config_path;
use heft_remote::default_hosts_path;
use heft_scanner::ScanOptions;
use heft_scanner::SnapshotStore;
use heft_ui::ThemeKind;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemeKind,
    pub show_inspector_on_startup: bool,
    pub default_tab: ResourceTab,
    pub default_disk_view: DiskViewMode,
    pub confirm_before_trash: bool,
    pub allow_permanent_delete: bool,
    pub auto_save_lens_rules: bool,

    pub snapshots_dir: String,
    #[serde(skip)]
    snapshot_directory_draft: Option<String>,
    pub lenses_config_path: String,
    pub hosts_config_path: String,
    pub snapshot_budget: heft_core::snapshot::SnapshotBudget,
    pub snapshot_max_nodes: usize,
    pub snapshot_include_history: bool,

    pub default_scan_path: String,
    pub scan_max_depth: usize,
    pub scan_include_hidden: bool,
    pub scan_same_filesystem: bool,
    pub skip_cloud_storage: bool,
    pub exclude_names: Vec<String>,

    pub local_poll_interval_ms: u64,
    pub remote_poll_interval_ms: u64,
    pub cpu_alert_threshold_pct: f32,
    pub mem_alert_threshold_pct: f32,
    pub default_dupe_min_size_kb: u64,

    pub auto_discover_ssh_config: bool,
    pub auto_provision_remote_agent: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        let home = dirs::home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".to_string());
        Self {
            theme: ThemeKind::Obsidian,
            show_inspector_on_startup: true,
            default_tab: ResourceTab::Overview,
            default_disk_view: DiskViewMode::Sunburst,
            confirm_before_trash: true,
            allow_permanent_delete: true,
            auto_save_lens_rules: true,
            snapshots_dir: String::new(),
            snapshot_directory_draft: None,
            lenses_config_path: String::new(),
            hosts_config_path: String::new(),
            snapshot_budget: Default::default(),
            snapshot_max_nodes: 60_000,
            snapshot_include_history: true,
            default_scan_path: home,
            scan_max_depth: 64,
            scan_include_hidden: true,
            scan_same_filesystem: true,
            skip_cloud_storage: true,
            exclude_names: vec![
                ".Spotlight-V100".to_string(),
                ".fseventsd".to_string(),
                ".Trashes".to_string(),
            ],
            local_poll_interval_ms: 1500,
            remote_poll_interval_ms: 4000,
            cpu_alert_threshold_pct: 85.0,
            mem_alert_threshold_pct: 85.0,
            default_dupe_min_size_kb: 64,
            auto_discover_ssh_config: true,
            auto_provision_remote_agent: true,
        }
    }
}

impl AppSettings {
    fn expand_user_path(raw: &str) -> PathBuf {
        let home = dirs::home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".to_string());
        PathBuf::from(expand_home(raw.trim(), &home))
    }

    pub fn edit_snapshot_directory(&mut self) -> &mut String {
        self.snapshot_directory_draft
            .get_or_insert_with(|| self.snapshots_dir.clone())
    }

    pub fn apply_snapshot_directory(&mut self) {
        if let Some(directory) = self.snapshot_directory_draft.take()
            && directory != self.snapshots_dir
        {
            self.snapshots_dir = directory;
            self.snapshot_budget.retention = heft_core::snapshot::Retention::StopSaving;
        }
    }

    pub fn resolved_snapshots_dir(&self) -> PathBuf {
        if self.snapshots_dir.trim().is_empty() {
            SnapshotStore::default_dir()
        } else {
            Self::expand_user_path(&self.snapshots_dir)
        }
    }

    pub fn resolved_lenses_path(&self) -> PathBuf {
        if self.lenses_config_path.trim().is_empty() {
            default_lens_config_path()
        } else {
            Self::expand_user_path(&self.lenses_config_path)
        }
    }

    pub fn resolved_hosts_path(&self) -> PathBuf {
        if self.hosts_config_path.trim().is_empty() {
            default_hosts_path()
        } else {
            Self::expand_user_path(&self.hosts_config_path)
        }
    }

    pub fn to_scan_options(&self) -> ScanOptions {
        ScanOptions {
            max_depth: self.scan_max_depth.clamp(1, 256),
            include_hidden: self.scan_include_hidden,
            same_filesystem: self.scan_same_filesystem,
            skip_cloud_storage: self.skip_cloud_storage,
            exclude_names: self.exclude_names.clone(),
        }
    }
}

pub fn default_settings_path() -> PathBuf {
    heft_config::directory().join("settings.yaml")
}

pub fn load_settings(path: &Path) -> AppSettings {
    if let Ok(text) = std::fs::read_to_string(path)
        && let Ok(parsed) = serde_yaml_ng::from_str::<AppSettings>(&text)
    {
        return parsed;
    }
    AppSettings::default()
}

pub fn save_settings(path: &Path, settings: &AppSettings) -> Result<()> {
    heft_config::save(path, settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_settings_yaml_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.yaml");

        let mut cfg = AppSettings {
            theme: ThemeKind::Dracula,
            local_poll_interval_ms: 900,
            snapshot_max_nodes: 45_000,
            auto_discover_ssh_config: false,
            ..Default::default()
        };
        cfg.exclude_names.push("DerivedData".into());

        cfg.snapshots_dir = "/snapshots/A".into();
        *cfg.edit_snapshot_directory() = "/snapshots/B".into();
        save_settings(&path, &cfg).unwrap();
        let loaded = load_settings(&path);
        assert_eq!(
            loaded.resolved_snapshots_dir(),
            PathBuf::from("/snapshots/A")
        );
        cfg.apply_snapshot_directory();
        assert_eq!(cfg.resolved_snapshots_dir(), PathBuf::from("/snapshots/B"));
        assert_eq!(loaded.theme, ThemeKind::Dracula);
        assert_eq!(loaded.local_poll_interval_ms, 900);
        assert_eq!(loaded.snapshot_max_nodes, 45_000);
        assert!(loaded.exclude_names.contains(&"DerivedData".to_string()));
        assert!(!loaded.auto_discover_ssh_config);
        assert_eq!(loaded.to_scan_options().max_depth, 64);
    }
}

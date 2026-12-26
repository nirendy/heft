use crate::state::{DiskViewMode, ResourceTab};
use anyhow::Result;
use heft_core::HostId;
use heft_core::format::expand_home;
use heft_lenses::default_lens_config_path;
use heft_remote::default_hosts_path;
use heft_scanner::ScanOptions;
use heft_scanner::SnapshotStore;
use heft_ui::ThemeKind;
use heft_ui::meters::MenuBarSettings;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Place {
    pub path: String,
    pub label: String,
    pub hidden: bool,
    pub custom: bool,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Places {
    pub entries: Vec<Place>,
    pub hide_volumes: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub hub_url: Option<String>,
    pub theme: ThemeKind,
    pub show_inspector_on_startup: bool,
    pub default_tab: ResourceTab,
    pub default_disk_view: DiskViewMode,
    pub confirm_before_trash: bool,
    pub allow_permanent_delete: bool,
    pub auto_save_lens_rules: bool,

    pub archive_destinations: Vec<heft_config::destinations::Destination>,
    pub snapshots_dir: String,
    pub lenses_config_path: String,
    pub hosts_config_path: String,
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

    pub host_groups: BTreeMap<String, String>,
    pub hidden_hosts: Vec<HostId>,
    pub places: BTreeMap<HostId, Places>,
    pub keep_latest: BTreeMap<String, BTreeSet<String>>,
    pub date_columns: BTreeSet<crate::dates::DateColumn>,
    pub hidden_lens_columns: BTreeSet<String>,
    pub auto_discover_ssh_config: bool,
    pub auto_provision_remote_agent: bool,
    pub menu_bar: MenuBarSettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        let home = dirs::home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".to_string());
        Self {
            hub_url: None,
            theme: ThemeKind::Obsidian,
            show_inspector_on_startup: true,
            default_tab: ResourceTab::Overview,
            default_disk_view: DiskViewMode::Sunburst,
            confirm_before_trash: true,
            allow_permanent_delete: true,
            auto_save_lens_rules: true,
            archive_destinations: Vec::new(),
            snapshots_dir: String::new(),
            lenses_config_path: String::new(),
            hosts_config_path: String::new(),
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
            host_groups: BTreeMap::new(),
            hidden_hosts: Vec::new(),
            places: BTreeMap::new(),
            keep_latest: BTreeMap::new(),
            date_columns: BTreeSet::from([crate::dates::DateColumn::Modified]),
            hidden_lens_columns: BTreeSet::new(),
            auto_discover_ssh_config: true,
            auto_provision_remote_agent: true,
            menu_bar: MenuBarSettings::default(),
        }
    }
}

impl AppSettings {
    pub fn resolved_hub_url(&self) -> Option<String> {
        self.hub_url
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                std::env::var("HEFT_HUB_URL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            })
    }
    pub fn host_group(&self, id: &HostId) -> Option<&str> {
        if *id == HostId::LOCAL {
            return None;
        }
        let label = self.host_groups.get(id.as_str())?.trim();
        (!label.is_empty()).then_some(label)
    }

    pub fn set_host_group(&mut self, id: &HostId, label: &str) {
        if *id == HostId::LOCAL || label.trim().is_empty() {
            self.host_groups.remove(id.as_str());
        } else {
            self.host_groups.insert(id.as_str().into(), label.into());
        }
    }

    pub fn host_visible(&self, id: &HostId) -> bool {
        *id == HostId::LOCAL || !self.hidden_hosts.contains(id)
    }

    pub fn set_host_visible(&mut self, id: &HostId, visible: bool) {
        self.hidden_hosts.retain(|other| other != id);
        if !visible && *id != HostId::LOCAL {
            self.hidden_hosts.push(id.clone());
        }
    }

    fn expand_user_path(raw: &str) -> PathBuf {
        let home = dirs::home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".to_string());
        PathBuf::from(expand_home(raw.trim(), &home))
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
    heft_config::destinations::settings_path()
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
        cfg.keep_latest.insert(
            "/example/versions".into(),
            BTreeSet::from(["0.1.13".into()]),
        );
        cfg.exclude_names.push("DerivedData".into());
        cfg.menu_bar.remote_interval_ms = 9000;

        save_settings(&path, &cfg).unwrap();
        let loaded = load_settings(&path);
        assert_eq!(loaded.keep_latest, cfg.keep_latest);
        assert_eq!(loaded.theme, ThemeKind::Dracula);
        assert_eq!(loaded.local_poll_interval_ms, 900);
        assert_eq!(loaded.snapshot_max_nodes, 45_000);
        assert!(loaded.exclude_names.contains(&"DerivedData".to_string()));
        assert!(!loaded.auto_discover_ssh_config);
        assert_eq!(loaded.menu_bar, cfg.menu_bar);
        assert_eq!(loaded.to_scan_options().max_depth, 64);
    }

    #[test]
    fn item_dates_persist_independently_from_lens_columns() {
        use crate::dates::DateColumn;
        let mut settings: AppSettings = serde_yaml_ng::from_str("{}").unwrap();
        assert_eq!(
            settings.date_columns,
            BTreeSet::from([DateColumn::Modified])
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prefs.yaml");
        settings.date_columns = BTreeSet::from([DateColumn::Created, DateColumn::Accessed]);
        save_settings(&path, &settings).unwrap();
        let restored = load_settings(&path);
        assert_eq!(restored.date_columns, settings.date_columns);
        assert!(restored.hidden_lens_columns.is_empty());
    }
}

use crate::disk::count_firmlinked_folders_once;
use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use heft_core::HostId;
use heft_core::snapshot::{HostSnapshot, SnapshotMeta};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SnapshotStore {
    dir: PathBuf,
}

impl SnapshotStore {
    pub fn default_dir() -> PathBuf {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("heft")
            .join("snapshots")
    }

    pub fn open_default() -> Result<Self> {
        Self::at(Self::default_dir())
    }

    pub fn at(dir: impl Into<PathBuf>) -> Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create snapshot dir {}", dir.display()))?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn validate_id(id: &str) -> Result<()> {
        if id.is_empty()
            || id.contains('/')
            || id.contains('\\')
            || id.contains("..")
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            bail!("invalid snapshot id '{id}'");
        }
        Ok(())
    }

    fn meta_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.meta.json"))
    }

    fn data_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.snap.json.gz"))
    }

    pub fn size_of(&self, id: &str) -> u64 {
        let files = [self.meta_path(id), self.data_path(id)];
        let sizes = files.iter().filter_map(|file| fs::metadata(file).ok());
        sizes.map(|file| file.len()).sum()
    }

    pub fn save(&self, snapshot: &HostSnapshot) -> Result<SnapshotMeta> {
        fs::create_dir_all(&self.dir)?;
        let mut snap = snapshot.clone();
        Self::validate_id(&snap.meta.id)?;

        let base_id = snap.meta.id.clone();
        let mut suffix = 1usize;
        while self.meta_path(&snap.meta.id).exists() || self.data_path(&snap.meta.id).exists() {
            snap.meta.id = format!("{base_id}-{suffix}");
            suffix += 1;
        }

        let data_tmp = self.dir.join(format!(".{}.snap.tmp", snap.meta.id));
        let meta_tmp = self.dir.join(format!(".{}.meta.tmp", snap.meta.id));
        let data_dst = self.data_path(&snap.meta.id);
        let meta_dst = self.meta_path(&snap.meta.id);

        {
            let file = File::create(&data_tmp)
                .with_context(|| format!("failed to create {}", data_tmp.display()))?;
            let mut gz = GzEncoder::new(BufWriter::new(file), Compression::fast());
            serde_json::to_writer(&mut gz, &snap)
                .context("failed to serialize compressed snapshot")?;
            let mut writer = gz.finish()?;
            std::io::Write::flush(&mut writer)?;
            writer.get_ref().sync_all()?;
        }
        fs::rename(&data_tmp, &data_dst)?;

        {
            let meta_bytes = serde_json::to_vec_pretty(&snap.meta)?;
            fs::write(&meta_tmp, meta_bytes)?;
        }
        fs::rename(&meta_tmp, &meta_dst)?;

        Ok(snap.meta)
    }

    pub fn list(&self, host_filter: Option<&HostId>) -> Result<Vec<SnapshotMeta>> {
        if !self.dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".meta.json") || name.starts_with('.') {
                continue;
            }
            if let Ok(bytes) = fs::read(&path)
                && let Ok(meta) = serde_json::from_slice::<SnapshotMeta>(&bytes)
                && host_filter.is_none_or(|h| &meta.host_id == h)
            {
                out.push(meta);
            }
        }
        out.sort_by_key(|item| std::cmp::Reverse(item.created_at_ms));
        Ok(out)
    }

    pub fn load_meta(&self, id: &str) -> Result<SnapshotMeta> {
        Self::validate_id(id)?;
        let path = self.meta_path(id);
        let bytes = fs::read(&path)
            .with_context(|| format!("snapshot metadata not found: {}", path.display()))?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn load(&self, id: &str) -> Result<HostSnapshot> {
        Self::validate_id(id)?;
        let path = self.data_path(id);
        let file = File::open(&path)
            .with_context(|| format!("snapshot archive not found: {}", path.display()))?;
        let gz = GzDecoder::new(BufReader::new(file));
        let mut snap: HostSnapshot =
            serde_json::from_reader(gz).context("failed to decompress/parse snapshot")?;
        if let Ok(meta) = self.load_meta(id) {
            snap.meta = meta;
        }
        if let Some(disk) = &mut snap.disk
            && count_firmlinked_folders_once(disk)
        {
            snap.meta.total_bytes = disk.total_bytes();
            snap.meta.total_files = disk.total_files();
            let _ = self.save_meta(&snap.meta);
        }
        Ok(snap)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        Self::validate_id(id)?;
        let meta = self.meta_path(id);
        let data = self.data_path(id);
        if !meta.exists() && !data.exists() {
            bail!("snapshot '{id}' not found");
        }
        if meta.exists() {
            fs::remove_file(meta)?;
        }
        if data.exists() {
            fs::remove_file(data)?;
        }
        Ok(())
    }

    pub fn rename(&self, id: &str, new_label: &str) -> Result<SnapshotMeta> {
        let mut meta = self.load_meta(id)?;
        meta.label = new_label.trim().to_string();
        self.save_meta(&meta)?;
        Ok(meta)
    }

    pub fn toggle_pin(&self, id: &str) -> Result<SnapshotMeta> {
        let mut meta = self.load_meta(id)?;
        meta.pinned = !meta.pinned;
        self.save_meta(&meta)?;
        Ok(meta)
    }

    fn save_meta(&self, meta: &SnapshotMeta) -> Result<()> {
        let staged = self.dir.join(format!(".{}.meta.tmp", meta.id));
        fs::write(&staged, serde_json::to_vec_pretty(meta)?)?;
        fs::rename(&staged, self.meta_path(&meta.id))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_core::resources::{CpuSnapshot, HostInfo, MemorySnapshot, TelemetrySnapshot};
    use heft_core::snapshot::SnapshotScope;
    use heft_core::tree::{DiskTree, NodeKind};

    #[test]
    fn a_saved_mac_scan_counts_firmlinked_folders_once() {
        let stats = |size| heft_core::tree::EntryStats {
            logical_size: size,
            allocated_size: size,
            file_count: 1,
            mtime: 0,
        };
        let mut tree = DiskTree::new("/");
        let mut folder =
            |parent, name: &str| tree.add_child(parent, name.into(), NodeKind::Dir, stats(0));
        let users = folder(0, "Users");
        let system = folder(0, "System");
        let volumes = folder(system, "Volumes");
        let data = folder(volumes, "Data");
        let same_users = folder(data, "Users");
        for (parent, name, size) in [
            (users, "photos", 700),
            (same_users, "photos", 700),
            (data, "only-here", 50),
        ] {
            tree.add_child(parent, name.into(), NodeKind::File, stats(size));
        }
        tree.finalize_sizes();
        let captured = heft_core::snapshot::CaptureData {
            disk: Some(&tree),
            telemetry: None,
            telemetry_history: vec![],
        };
        let scope = SnapshotScope::only(heft_core::Resource::Disk);
        let snap = HostSnapshot::capture(HostId::LOCAL, "mac", "all", captured, scope, 10_000);
        let folder = tempfile::tempdir().unwrap();
        let store = SnapshotStore::at(folder.path()).unwrap();
        let saved = store.save(&snap).unwrap();
        assert_eq!(saved.total_bytes, 1_450);

        let opened = store.load(&saved.id).unwrap();
        assert_eq!(opened.disk.unwrap().total_bytes(), 750);
        assert_eq!(store.list(None).unwrap()[0].total_bytes, 750);
    }

    #[test]
    fn test_snapshot_store_round_trip_and_mutations() {
        let dir = tempfile::tempdir().unwrap();
        let store = SnapshotStore::at(dir.path()).unwrap();

        let mut tree = DiskTree::new("/tmp/project");
        tree.add_child(
            0,
            "main.bin".into(),
            NodeKind::File,
            heft_core::tree::EntryStats {
                logical_size: 1234,
                allocated_size: 4096,
                file_count: 1,
                mtime: 0,
            },
        );
        tree.finalize_sizes();

        let snap = HostSnapshot::capture(
            HostId::LOCAL,
            "demo-worker",
            "baseline",
            heft_core::snapshot::CaptureData {
                disk: Some(&tree),
                telemetry: None,
                telemetry_history: vec![],
            },
            SnapshotScope::only(heft_core::Resource::Disk),
            10_000,
        );
        let saved = store.save(&snap).unwrap();
        assert_eq!(saved.label, "baseline");
        assert_eq!(saved.total_bytes, 4096);
        assert!(saved.includes(heft_core::Resource::Disk));

        let saved2 = store.save(&snap).unwrap();
        assert_ne!(saved.id, saved2.id);

        let all = store.list(None).unwrap();
        assert_eq!(all.len(), 2);

        let pinned = store.toggle_pin(&saved.id).unwrap();
        assert!(pinned.pinned);

        let renamed = store.rename(&saved.id, "after cargo clean").unwrap();
        assert_eq!(renamed.label, "after cargo clean");

        let loaded = store.load(&saved.id).unwrap();
        assert_eq!(loaded.meta.label, "after cargo clean");
        assert!(loaded.meta.pinned);
        assert_eq!(loaded.disk.unwrap().total_bytes(), 4096);

        let tel = TelemetrySnapshot {
            timestamp_ms: 10,
            host: HostInfo {
                id: HostId::LOCAL,
                label: "demo-worker".into(),
                hostname: "ws".into(),
                os: "macos".into(),
                arch: "aarch64".into(),
                cpu_brand: "M".into(),
                core_count: 8,
                total_memory: 16_000_000_000,
                boot_id: None,
                is_remote: false,
            },
            cpu: CpuSnapshot {
                total_pct: 42.0,
                per_core_pct: vec![42.0; 8],
                load_avg: [1.5, 1.2, 1.0],
            },
            memory: MemorySnapshot {
                total_bytes: 16_000_000_000,
                used_bytes: 8_000_000_000,
                available_bytes: 8_000_000_000,
                swap_total: 0,
                swap_used: 0,
                pressure: None,
            },
            ..Default::default()
        };
        let tel_snap = HostSnapshot::capture(
            HostId::LOCAL,
            "demo-worker",
            "cpu-mem-only",
            heft_core::snapshot::CaptureData {
                disk: None,
                telemetry: Some(tel.clone()),
                telemetry_history: vec![tel],
            },
            SnapshotScope::telemetry_only(),
            0,
        );
        let tel_saved = store.save(&tel_snap).unwrap();
        assert!(!tel_saved.includes(heft_core::Resource::Disk));
        assert!(tel_saved.includes(heft_core::Resource::Cpu));
        assert!(tel_saved.includes(heft_core::Resource::Memory));
        let tel_loaded = store.load(&tel_saved.id).unwrap();
        assert!(tel_loaded.disk.is_none());
        assert_eq!(tel_loaded.telemetry_history.len(), 1);

        store.delete(&saved2.id).unwrap();
        assert_eq!(store.list(None).unwrap().len(), 2);
    }
}

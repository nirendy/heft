use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use heft_core::HostId;
use heft_core::snapshot::{HostSnapshot, Retention, SnapshotBudget, SnapshotMeta};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

#[derive(Debug, Clone)]
pub struct SnapshotStore {
    dir: PathBuf,
}

#[derive(Debug, Default, Clone)]
pub struct SnapshotUsage {
    pub directory: PathBuf,
    pub bytes: u64,
    pub pinned_bytes: u64,
    pub count: usize,
    pub incomplete_count: usize,
    pub oldest: Option<(String, i64, u64)>,
}

#[derive(Debug)]
pub struct BudgetExceeded {
    pub required_bytes: u64,
}

impl std::fmt::Display for BudgetExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "snapshot budget exceeded by {} bytes",
            self.required_bytes
        )
    }
}

impl std::error::Error for BudgetExceeded {}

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

    pub fn save(&self, snapshot: &HostSnapshot) -> Result<SnapshotMeta> {
        self.publish(snapshot, None).map(|(meta, _)| meta)
    }

    pub fn save_with_budget(
        &self,
        snapshot: &HostSnapshot,
        budget: SnapshotBudget,
    ) -> Result<(SnapshotMeta, usize)> {
        self.publish(snapshot, Some(budget))
    }

    pub fn inventory(&self) -> Result<(Vec<SnapshotMeta>, SnapshotUsage)> {
        self.read_inventory(None)
    }

    pub fn list(&self, host_filter: Option<&HostId>) -> Result<Vec<SnapshotMeta>> {
        if !self.dir.try_exists()? {
            return Ok(Vec::new());
        }
        self.read_inventory(host_filter).map(|(list, _)| list)
    }

    fn read_inventory(
        &self,
        host_filter: Option<&HostId>,
    ) -> Result<(Vec<SnapshotMeta>, SnapshotUsage)> {
        let dir = File::open(&self.dir)?;
        dir.lock_shared()?;
        let Inventory { complete, usage } = self.measure(host_filter)?;
        Ok((complete.into_iter().map(|(meta, _)| meta).collect(), usage))
    }

    fn publish(
        &self,
        snapshot: &HostSnapshot,
        budget: Option<SnapshotBudget>,
    ) -> Result<(SnapshotMeta, usize)> {
        Self::validate_id(&snapshot.meta.id)?;
        let _lock = self.lock()?;
        let mut meta = snapshot.meta.clone();
        let mut suffix = 1usize;
        while self.meta_path(&meta.id).try_exists()? || self.data_path(&meta.id).try_exists()? {
            meta.id = format!("{}-{suffix}", snapshot.meta.id);
            suffix += 1;
        }
        let mut data = NamedTempFile::new_in(&self.dir)?;
        let mut gz = GzEncoder::new(BufWriter::new(data.as_file_mut()), Compression::fast());
        if snapshot.meta.id == meta.id {
            serde_json::to_writer(&mut gz, snapshot)?;
        } else {
            let mut distinct = snapshot.clone();
            distinct.meta = meta.clone();
            serde_json::to_writer(&mut gz, &distinct)?;
        }
        let mut writer = gz.finish()?;
        std::io::Write::flush(&mut writer)?;
        writer.get_ref().sync_all()?;
        drop(writer);
        let metadata = serde_json::to_vec_pretty(&meta)?;
        let mut sidecar = NamedTempFile::new_in(&self.dir)?;
        std::io::Write::write_all(&mut sidecar, &metadata)?;
        sidecar.as_file().sync_all()?;
        let mut remove = Vec::new();
        if let Some(budget) = budget {
            let inventory = self.measure(None)?;
            let incoming = data.as_file().metadata()?.len() + metadata.len() as u64;
            let mut needed = inventory
                .usage
                .bytes
                .saturating_add(incoming)
                .saturating_sub(budget.bytes());
            if budget.retention == Retention::OldestUnpinned {
                for (candidate, bytes) in inventory.eviction_candidates() {
                    if needed == 0 {
                        break;
                    }
                    needed = needed.saturating_sub(*bytes);
                    remove.push(candidate.id.clone());
                }
            }
            if needed > 0 {
                return Err(BudgetExceeded {
                    required_bytes: needed,
                }
                .into());
            }
        }
        let path = self.data_path(&meta.id);
        data.persist_noclobber(&path)?;
        if let Err(err) = sidecar.persist_noclobber(self.meta_path(&meta.id)) {
            fs::remove_file(path)?;
            return Err(err.into());
        }
        for id in &remove {
            self.remove_unpinned(id)?;
        }
        Ok((meta, remove.len()))
    }

    fn lock(&self) -> Result<File> {
        let dir = File::open(&self.dir)?;
        dir.lock()?;
        Ok(dir)
    }

    fn measure(&self, host_filter: Option<&HostId>) -> Result<Inventory> {
        let mut usage = SnapshotUsage {
            directory: self.dir.clone(),
            ..Default::default()
        };
        let mut complete = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".meta.json") || name.starts_with('.') {
                continue;
            }
            let sidecar = fs::symlink_metadata(&path)?;
            anyhow::ensure!(sidecar.is_file(), "invalid snapshot pair");
            let Ok(meta) = serde_json::from_slice::<SnapshotMeta>(&fs::read(&path)?) else {
                continue;
            };
            if Self::validate_id(&meta.id).is_err()
                || self.meta_path(&meta.id) != path
                || host_filter.is_some_and(|host| host != &meta.host_id)
            {
                continue;
            }
            let archive = match fs::symlink_metadata(self.data_path(&meta.id)) {
                Ok(data) => {
                    anyhow::ensure!(data.is_file(), "invalid snapshot pair");
                    Some(data.len())
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
                Err(err) => return Err(err.into()),
            };
            let size = sidecar.len() + archive.unwrap_or_default();
            usage.bytes += size;
            if meta.pinned {
                usage.pinned_bytes += size;
            }
            if archive.is_some() {
                complete.push((meta, size));
            } else {
                usage.incomplete_count += 1;
            }
        }
        complete.sort_by_key(|(meta, _)| std::cmp::Reverse(meta.created_at_ms));
        usage.count = complete.len();
        let mut inventory = Inventory { complete, usage };
        let oldest = inventory
            .eviction_candidates()
            .next()
            .map(|(meta, size)| (meta.label.clone(), meta.created_at_ms, *size));
        inventory.usage.oldest = oldest;
        Ok(inventory)
    }

    pub fn load_meta(&self, id: &str) -> Result<SnapshotMeta> {
        Self::validate_id(id)?;
        let path = self.meta_path(id);
        let bytes = fs::read(&path)
            .with_context(|| format!("snapshot metadata not found: {}", path.display()))?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn load(&self, id: &str) -> Result<HostSnapshot> {
        self.load_while(id, || true)
    }

    pub fn load_while(&self, id: &str, keep_reading: impl Fn() -> bool) -> Result<HostSnapshot> {
        Self::validate_id(id)?;
        let path = self.data_path(id);
        let file = File::open(&path)
            .with_context(|| format!("snapshot archive not found: {}", path.display()))?;
        let gz = BufReader::new(GzDecoder::new(BufReader::new(ArchiveReader {
            file,
            keep_reading,
        })));
        let mut snap: HostSnapshot =
            serde_json::from_reader(gz).context("failed to decompress/parse snapshot")?;
        if let Ok(meta) = self.load_meta(id) {
            snap.meta = meta;
        }
        Ok(snap)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let _lock = self.lock()?;
        self.remove_unpinned(id)
    }

    fn remove_unpinned(&self, id: &str) -> Result<()> {
        let saved = self.load_meta(id)?;
        anyhow::ensure!(
            saved.id == id && !saved.pinned,
            "snapshot pinned or changed"
        );
        let meta = self.meta_path(id);
        let data = self.data_path(id);
        fs::remove_file(data)?;
        fs::remove_file(meta)?;
        Ok(())
    }

    pub fn rename(&self, id: &str, new_label: &str) -> Result<SnapshotMeta> {
        let _lock = self.lock()?;
        let mut meta = self.load_meta(id)?;
        meta.label = new_label.trim().to_string();
        let meta_tmp = self.dir.join(format!(".{id}.meta.tmp"));
        fs::write(&meta_tmp, serde_json::to_vec_pretty(&meta)?)?;
        fs::rename(&meta_tmp, self.meta_path(id))?;
        Ok(meta)
    }

    pub fn toggle_pin(&self, id: &str) -> Result<SnapshotMeta> {
        let _lock = self.lock()?;
        let mut meta = self.load_meta(id)?;
        meta.pinned = !meta.pinned;
        let meta_tmp = self.dir.join(format!(".{id}.meta.tmp"));
        fs::write(&meta_tmp, serde_json::to_vec_pretty(&meta)?)?;
        fs::rename(&meta_tmp, self.meta_path(id))?;
        Ok(meta)
    }
}

struct Inventory {
    complete: Vec<(SnapshotMeta, u64)>,
    usage: SnapshotUsage,
}

impl Inventory {
    fn eviction_candidates(&self) -> impl Iterator<Item = &(SnapshotMeta, u64)> {
        self.complete.iter().rev().filter(|(meta, _)| !meta.pinned)
    }
}

struct ArchiveReader<F> {
    file: File,
    keep_reading: F,
}

impl<F: Fn() -> bool> Read for ArchiveReader<F> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if !(self.keep_reading)() {
            return Err(std::io::ErrorKind::ConnectionAborted.into());
        }
        self.file.read(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_core::resources::{CpuSnapshot, HostInfo, MemorySnapshot, TelemetrySnapshot};
    use heft_core::snapshot::SnapshotScope;
    use heft_core::tree::{DiskTree, NodeKind};

    #[test]
    fn missing_archive_preserves_sidecar_without_blocking_inventory_or_saving() {
        let dir = tempfile::tempdir().unwrap();
        let store = SnapshotStore::at(dir.path()).unwrap();
        let snap = HostSnapshot::capture(
            HostId::LOCAL,
            "demo-worker",
            "baseline",
            heft_core::snapshot::CaptureData {
                disk: Some(&DiskTree::new("/tmp/project")),
                telemetry: None,
                telemetry_history: vec![],
            },
            SnapshotScope::disk_only(),
            0,
        );
        let sidecar = store.meta_path(&snap.meta.id);
        let bytes = serde_json::to_vec(&snap.meta).unwrap();
        fs::write(&sidecar, &bytes).unwrap();
        let (list, usage) = store.inventory().unwrap();
        assert!(list.is_empty());
        assert_eq!(usage.incomplete_count, 1);
        assert_eq!(usage.bytes, bytes.len() as u64);
        assert!(usage.oldest.is_none());
        assert!(store.delete(&snap.meta.id).is_err());

        let (saved, removed) = store
            .save_with_budget(&snap, SnapshotBudget::default())
            .unwrap();
        assert_eq!(removed, 0);
        let (list, usage) = store.inventory().unwrap();
        assert_eq!(usage.count, 1);
        assert_eq!(usage.incomplete_count, 1);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, saved.id);
        assert_eq!(fs::read(sidecar).unwrap(), bytes);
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
            SnapshotScope::disk_only(),
            10_000,
        );
        let saved = store.save(&snap).unwrap();
        assert_eq!(saved.label, "baseline");
        assert_eq!(saved.total_bytes, 4096);
        assert!(saved.includes_disk());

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
            volumes: vec![],
            processes: vec![],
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
        assert!(!tel_saved.includes_disk());
        assert!(tel_saved.includes_cpu());
        assert!(tel_saved.includes_memory());
        let tel_loaded = store.load(&tel_saved.id).unwrap();
        assert!(tel_loaded.disk.is_none());
        assert_eq!(tel_loaded.telemetry_history.len(), 1);

        store.delete(&saved2.id).unwrap();
        assert_eq!(store.list(None).unwrap().len(), 2);
    }
}

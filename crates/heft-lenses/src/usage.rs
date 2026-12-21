use crate::{
    LensEngine, ResourceKind, classifier::extract_disk_atoms, rules::applicable_dimensions,
};
use anyhow::{Result, ensure};
use heft_core::{resources::ProcessInfo, tree::DiskTree};
use std::collections::BTreeMap;

#[derive(Default, serde::Serialize)]
pub struct UsageGroup {
    pub marks: Vec<Option<String>>,
    pub disk_bytes: u64,
    pub cpu_pct: f64,
}

impl LensEngine {
    pub fn group_usage(
        &self,
        tree: &DiskTree,
        processes: &[ProcessInfo],
        dimensions: &[String],
    ) -> Result<Vec<UsageGroup>> {
        ensure!(
            !dimensions.is_empty(),
            "Choose at least one shared Lens dimension"
        );
        for resource in [ResourceKind::Disk, ResourceKind::Cpu] {
            let supported = applicable_dimensions(&self.config.dimensions, resource);
            for (index, name) in dimensions.iter().enumerate() {
                ensure!(
                    !dimensions[..index].contains(name),
                    "Duplicate dimension: {name}"
                );
                ensure!(
                    supported.iter().any(|d| &d.dimension == name),
                    "{name} is not a configured {} dimension",
                    resource.as_str()
                );
            }
        }
        let key = |marks: &BTreeMap<String, String>| {
            dimensions
                .iter()
                .map(|name| marks.get(name).cloned())
                .collect::<Vec<_>>()
        };
        let mut groups = BTreeMap::<_, UsageGroup>::new();
        for atom in extract_disk_atoms(tree, &self.disk) {
            groups.entry(key(&atom.marks)).or_default().disk_bytes += atom.bytes;
        }
        for process in processes
            .iter()
            .filter(|p| p.cpu_pct.is_finite() && p.cpu_pct > 0.0)
        {
            let marks = self.cpu.classify_process(process);
            groups.entry(key(&marks)).or_default().cpu_pct += f64::from(process.cpu_pct);
        }
        let mut rows: Vec<_> = groups
            .into_iter()
            .map(|(marks, values)| UsageGroup { marks, ..values })
            .collect();
        rows.sort_by(|a, b| {
            b.disk_bytes
                .cmp(&a.disk_bytes)
                .then_with(|| b.cpu_pct.total_cmp(&a.cpu_pct))
        });
        Ok(rows)
    }
}

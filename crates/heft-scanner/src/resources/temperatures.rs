use heft_core::resources::ResourceDetails;
use std::time::{Duration, Instant};
use sysinfo::Components;

#[derive(Default)]
pub(super) struct Temperatures {
    pub readings: Vec<(String, f32)>,
    sensors: Option<Components>,
    updated: Option<Instant>,
    chip: Option<f32>,
    storage: Option<f32>,
}

impl Temperatures {
    pub fn read(&mut self, out: &mut ResourceDetails) {
        if self
            .updated
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(5))
        {
            self.refresh();
            self.updated = Some(Instant::now());
        }
        out.chip_celsius = self.chip;
        out.storage_celsius = self.storage;
    }

    fn refresh(&mut self) {
        self.readings.clear();
        self.chip = None;
        self.storage = None;
        let first = self.sensors.is_none();
        if first {
            self.sensors = Components::new_with_refreshed_list().ok();
        }
        let Some(sensors) = self.sensors.as_mut() else {
            return;
        };
        for sensor in sensors.iter_mut() {
            if !first {
                sensor.refresh();
            }
            let Some(value) = sensor.temperature().filter(|v| (-40.0..=150.0).contains(v)) else {
                continue;
            };
            let label = sensor.label();
            self.readings.push((label.to_string(), value));
            let peak = if label.starts_with("PMU tdie")
                || label.starts_with("PMU2 tdie")
                || label.starts_with("coretemp Package")
                || label.starts_with("k10temp Tdie")
                || label.starts_with("PECI CPU")
            {
                &mut self.chip
            } else if label.starts_with("NAND CH") || label.starts_with("nvme Composite") {
                &mut self.storage
            } else {
                continue;
            };
            *peak = Some(peak.unwrap_or(value).max(value));
        }
    }
}

use crate::format::{format_bytes, format_bytes_signed};
use crate::resources::{ProcessInfo, TelemetrySnapshot};
use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    #[default]
    Disk,
    Cpu,
    Memory,
    Network,
}

impl Resource {
    pub const ALL: [Self; 4] = [Self::Disk, Self::Cpu, Self::Memory, Self::Network];
    pub const OF_PROCESSES: [Self; 3] = [Self::Cpu, Self::Memory, Self::Network];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disk => "disk",
            Self::Cpu => "cpu",
            Self::Memory => "memory",
            Self::Network => "network",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Disk => "Disk",
            Self::Cpu => "CPU",
            Self::Memory => "Memory",
            Self::Network => "Network",
        }
    }

    pub fn unit(self) -> AmountUnit {
        match self {
            Self::Disk | Self::Memory => AmountUnit::Bytes,
            Self::Cpu => AmountUnit::CpuHundredths,
            Self::Network => AmountUnit::BytesPerSecond,
        }
    }

    pub fn used_by(self, process: &ProcessInfo) -> u64 {
        match self {
            Self::Disk => 0,
            Self::Cpu => cpu_hundredths(process.cpu_pct.max(0.0)) as u64,
            Self::Memory => process.effective_memory_bytes(),
            Self::Network => process.network.unwrap_or_default().per_sec(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Load(pub [u64; Resource::OF_PROCESSES.len()]);

impl Load {
    pub fn from_each(amount: impl Fn(Resource) -> u64) -> Self {
        Self(Resource::OF_PROCESSES.map(amount))
    }

    pub fn of_machine(sample: &TelemetrySnapshot) -> Self {
        Self::from_each(|resource| match resource {
            Resource::Disk => 0,
            Resource::Cpu => cpu_hundredths(sample.cpu.total_pct.max(0.0)) as u64,
            Resource::Memory => sample.memory.used_bytes,
            Resource::Network => sample.network.unwrap_or_default().per_sec(),
        })
    }

    pub fn of_process(process: &ProcessInfo) -> Self {
        Self::from_each(|resource| resource.used_by(process))
    }

    pub fn of(self, resource: Resource) -> u64 {
        let mut each = Resource::OF_PROCESSES.into_iter().zip(self.0);
        each.find(|(of, _)| *of == resource)
            .map_or(0, |(_, amount)| amount)
    }

    pub fn plus(self, other: Self) -> Self {
        Self::from_each(|resource| self.of(resource).saturating_add(other.of(resource)))
    }

    pub fn times(self, count: u64) -> Self {
        Self(self.0.map(|amount| amount.saturating_mul(count)))
    }

    pub fn shared_by(self, count: u64) -> Self {
        Self(self.0.map(|amount| amount / count.max(1)))
    }

    pub fn or_higher(self, other: Self) -> Self {
        Self::from_each(|resource| self.of(resource).max(other.of(resource)))
    }
}

pub(crate) fn cpu_hundredths(pct: f32) -> i64 {
    (f64::from(pct) * 100.0).round() as i64
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmountUnit {
    #[default]
    Bytes,
    BytesPerSecond,
    CpuHundredths,
}

impl AmountUnit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bytes => "bytes",
            Self::BytesPerSecond => "bytes_per_second",
            Self::CpuHundredths => "cpu_hundredths",
        }
    }

    pub fn named(name: Option<&String>) -> Self {
        let known = [Self::BytesPerSecond, Self::CpuHundredths];
        let named = |unit: &Self| name.is_some_and(|name| name == unit.as_str());
        known.into_iter().find(named).unwrap_or_default()
    }

    pub fn format(self, amount: u64) -> String {
        match self {
            Self::Bytes => format_bytes(amount),
            Self::BytesPerSecond => format!("{}/s", format_bytes(amount)),
            Self::CpuHundredths => format!("{:.1}%", amount as f64 / 100.0),
        }
    }

    pub fn format_change(self, change: i64) -> String {
        match self {
            Self::Bytes => format_bytes_signed(change),
            Self::BytesPerSecond => format!("{}/s", format_bytes_signed(change)),
            Self::CpuHundredths => format!("{:+.1}%", change as f64 / 100.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::ProcessTraffic;

    #[test]
    fn each_resource_reads_and_shows_its_own_amount() {
        let process = ProcessInfo {
            cpu_pct: 12.34,
            rss_bytes: 2048,
            network: Some(ProcessTraffic {
                received_per_sec: 1000,
                sent_per_sec: 24,
            }),
            ..Default::default()
        };
        let shown = Resource::ALL.map(|of| of.unit().format(of.used_by(&process)));
        assert_eq!(shown, ["0 B", "12.3%", "2.00 KiB", "1.00 KiB/s"]);
        for resource in Resource::ALL {
            let unit = resource.unit();
            assert_eq!(AmountUnit::named(Some(&unit.as_str().into())), unit);
        }
        assert_eq!(AmountUnit::named(None), AmountUnit::Bytes);
    }
}

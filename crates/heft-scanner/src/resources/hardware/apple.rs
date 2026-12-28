use super::{Gpu, HardwareSnapshot, busiest, percent};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_io_kit::{
    IOIteratorNext, IOObjectRelease, IORegistryEntryCreateCFProperty, IOServiceGetMatchingServices,
    IOServiceMatching,
};
use std::ffi::CStr;

type Properties = CFDictionary<CFString, CFType>;

struct Service(u32);
impl Drop for Service {
    fn drop(&mut self) {
        IOObjectRelease(self.0);
    }
}

impl Service {
    fn property(&self, name: &'static str) -> Option<CFRetained<CFType>> {
        let key = CFString::from_static_str(name);
        unsafe { IORegistryEntryCreateCFProperty(self.0, Some(&key), None, 0) }
    }

    fn dictionary(&self, name: &'static str) -> Option<CFRetained<Properties>> {
        let dict = self.property(name)?.downcast::<CFDictionary>().ok()?;
        Some(unsafe { CFRetained::cast_unchecked::<Properties>(dict) })
    }
}

fn visit(class: &CStr, mut read: impl FnMut(&Service)) -> Option<()> {
    let matching = unsafe { IOServiceMatching(class.as_ptr().cast()) }?;
    let mut iter = 0;
    let result = unsafe {
        IOServiceGetMatchingServices(
            0,
            Some(CFRetained::<CFDictionary>::from(&matching)),
            &mut iter,
        )
    };
    if result != 0 || iter == 0 {
        return None;
    }
    let iterator = Service(iter);
    loop {
        let id = IOIteratorNext(iterator.0);
        if id == 0 {
            break;
        }
        read(&Service(id));
    }
    Some(())
}

fn integer(value: CFRetained<CFType>) -> Option<i64> {
    value.downcast::<CFNumber>().ok()?.as_i64()
}

fn field(dict: &Properties, name: &'static str) -> Option<u64> {
    integer(dict.get(&CFString::from_static_str(name))?)?
        .try_into()
        .ok()
}

pub(in crate::resources) fn disks() -> Option<[u64; 2]> {
    let mut total = None;
    visit(c"IOBlockStorageDriver", |device| {
        let Some(dict) = device.dictionary("Statistics") else {
            return;
        };
        if let (Some(r), Some(w)) = (field(&dict, "Bytes (Read)"), field(&dict, "Bytes (Write)")) {
            let sums = total.get_or_insert([0u64; 2]);
            sums[0] += r;
            sums[1] += w;
        }
    })?;
    total
}

pub(super) fn gpu(out: &mut HardwareSnapshot) {
    out.gpus.clear();
    visit(c"IOAccelerator", |device| {
        let Some(stats) = device.dictionary("PerformanceStatistics") else {
            return;
        };
        let model = device
            .property("model")
            .and_then(|model| model.downcast::<CFString>().ok());
        let usage = field(&stats, "Device Utilization %").filter(|pct| *pct <= 100);
        out.gpus.push(Gpu {
            name: model.map_or_else(String::new, |model| model.to_string()),
            usage_pct: usage.map(|pct| pct as f32),
            memory_used: field(&stats, "In use system memory"),
            ..Gpu::default()
        });
    });
    out.gpu_pct = busiest(&out.gpus);
}

pub(super) fn power(out: &mut HardwareSnapshot) {
    visit(c"AppleSmartBattery", |device| {
        let number = |name| -> Option<u64> { integer(device.property(name)?)?.try_into().ok() };
        let flag = |name| {
            Some(
                device
                    .property(name)?
                    .downcast::<CFBoolean>()
                    .ok()?
                    .as_bool(),
            )
        };
        out.battery_pct = number("CurrentCapacity")
            .zip(number("MaxCapacity"))
            .and_then(|(n, d)| percent(n, d));
        out.charging = flag("IsCharging");
        out.plugged_in = flag("ExternalConnected");
        out.cycles = number("CycleCount").and_then(|v| v.try_into().ok());
        let volts = number("Voltage").map(|v| v as f32 / 1000.);
        let current = device.property("Amperage").and_then(integer);
        out.battery_watts = current
            .zip(volts)
            .map(|(ma, v)| (ma as i32).unsigned_abs() as f32 * v / 1000.);
        if let Some(data) = device.dictionary("BatteryData") {
            out.battery_health_pct = field(&data, "NominalChargeCapacity")
                .zip(field(&data, "DesignCapacity"))
                .and_then(|(n, d)| percent(n, d));
        }
    });
}

#[derive(Default)]
pub(super) struct Instruments {
    frequency: std::sync::OnceLock<Option<macpow::ioreport::IOReportSampler>>,
    previous: Option<macpow::ioreport::Sample>,
    fans: Option<Option<macpow::smc::SmcConnection>>,
}

impl Instruments {
    pub(super) fn clocks(&mut self, out: &mut HardwareSnapshot) {
        out.efficiency_mhz = None;
        out.performance_mhz = None;
        if !cfg!(target_arch = "aarch64") {
            return;
        }
        let Some(reader) = self
            .frequency
            .get_or_init(|| macpow::ioreport::IOReportSampler::new().ok())
        else {
            return;
        };
        let Ok(next) = reader.sample() else { return };
        if let Some(last) = self.previous.replace(next)
            && let Some(current) = self.previous.as_ref()
            && let Ok(soc) = reader.parse_power(&last, current)
        {
            out.efficiency_mhz = Some(u64::from(soc.ecpu_freq_mhz)).filter(|v| *v > 0);
            out.performance_mhz = Some(u64::from(soc.pcpu_freq_mhz)).filter(|v| *v > 0);
        }
    }

    pub(super) fn fans(&mut self, out: &mut HardwareSnapshot) {
        if let Some(smc) = self
            .fans
            .get_or_insert_with(|| macpow::smc::SmcConnection::open().ok())
        {
            out.fan_rpm = smc
                .read_fans()
                .iter()
                .map(|f| f.actual_rpm)
                .filter(|r| r.is_finite() && *r >= 0.)
                .map(|r| r.round() as u32)
                .max();
        }
    }
}

#[derive(Default)]
pub(super) struct Accessories {
    pending: Option<std::thread::JoinHandle<Vec<(String, u8)>>>,
    started: Option<std::time::Instant>,
}
impl Accessories {
    pub(super) fn refresh(&mut self, out: &mut HardwareSnapshot) {
        if self.pending.as_ref().is_some_and(|job| job.is_finished())
            && let Some(job) = self.pending.take()
        {
            out.bluetooth = job.join().unwrap_or_default();
        }
        if self.pending.is_none()
            && self
                .started
                .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(60))
        {
            self.started = Some(std::time::Instant::now());
            self.pending = std::thread::Builder::new().spawn(accessories).ok();
        }
    }
}

fn accessories() -> Vec<(String, u8)> {
    let mut levels = Vec::new();
    for device in macpow::peripherals::read_bluetooth_devices()
        .into_iter()
        .filter(|d| d.connected)
    {
        for (part, level) in device.batteries {
            if let Some(pct) = level
                .trim_end_matches('%')
                .parse::<u8>()
                .ok()
                .filter(|v| *v <= 100)
            {
                let label = format!("{} {}", device.name, part);
                levels.push((label.trim().to_owned(), pct));
            }
        }
    }
    levels
}

use super::{HardwareSnapshot, percent};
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
    visit(c"IOAccelerator", |device| {
        let Some(stats) = device.dictionary("PerformanceStatistics") else {
            return;
        };
        if let Some(pct) = field(&stats, "Device Utilization %").filter(|p| *p <= 100)
            && out.gpu_pct.is_none_or(|old| old < pct as f32)
        {
            out.gpu_pct = Some(pct as f32);
            out.gpu_memory_bytes = field(&stats, "In use system memory");
        }
    });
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
        out.battery_volts = number("Voltage").map(|v| v as f32 / 1000.);
        let current = device.property("Amperage").and_then(integer);
        out.battery_watts = current
            .zip(out.battery_volts)
            .map(|(ma, v)| (ma as i32).unsigned_abs() as f32 * v / 1000.);
        if let Some(data) = device.dictionary("BatteryData") {
            out.battery_health_pct = field(&data, "NominalChargeCapacity")
                .zip(field(&data, "DesignCapacity"))
                .and_then(|(n, d)| percent(n, d));
        }
    });
}

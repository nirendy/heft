use super::{HardwareSnapshot, percent};
use std::{fs, path::Path};

fn number(path: &Path, name: &str) -> Option<u64> {
    fs::read_to_string(path.join(name))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn magnitude(path: &Path, name: &str) -> Option<f32> {
    Some(
        fs::read_to_string(path.join(name))
            .ok()?
            .trim()
            .parse::<i64>()
            .ok()?
            .unsigned_abs() as f32
            / 1e6,
    )
}

pub(super) fn gpu(out: &mut HardwareSnapshot) {
    let Ok(cards) = fs::read_dir("/sys/class/drm") else {
        return;
    };
    for card in cards.flatten() {
        let name = card.file_name();
        let Some(index) = name.to_str().and_then(|s| s.strip_prefix("card")) else {
            continue;
        };
        if index.parse::<u32>().is_err() {
            continue;
        }
        let device = card.path().join("device");
        if let Some(pct) = number(&device, "gpu_busy_percent").filter(|v| *v <= 100)
            && out.gpu_pct.is_none_or(|prior| prior < pct as f32)
        {
            out.gpu_pct = Some(pct as f32);
            out.gpu_memory_bytes = number(&device, "mem_info_vram_used");
        }
    }
}

fn fastest_fan(monitors: &Path) -> Option<u32> {
    fs::read_dir(monitors)
        .ok()?
        .flatten()
        .flat_map(|monitor| [monitor.path(), monitor.path().join("device")])
        .flat_map(|folder| fs::read_dir(folder).into_iter().flatten().flatten())
        .filter(|file| {
            let name = file.file_name();
            let name = name.to_string_lossy();
            name.starts_with("fan") && name.ends_with("_input")
        })
        .filter_map(|file| fs::read_to_string(file.path()).ok()?.trim().parse().ok())
        .max()
}

pub(super) fn power(out: &mut HardwareSnapshot) {
    out.fan_rpm = fastest_fan(Path::new("/sys/class/hwmon"));
    let Ok(devices) = fs::read_dir("/sys/class/power_supply") else {
        return;
    };
    for device in devices.flatten() {
        let path = device.path();
        let kind = fs::read_to_string(path.join("type")).unwrap_or_default();
        if kind.trim() == "Mains" {
            if let Some(online) = number(&path, "online") {
                out.plugged_in = Some(online != 0 || out.plugged_in == Some(true));
            }
        } else if kind.trim() == "Battery"
            && fs::read_to_string(path.join("scope")).is_ok_and(|s| s.trim() == "Device")
        {
            if fs::read_to_string(path.join("device/uevent"))
                .is_ok_and(|s| s.contains("HID_ID=0005:"))
                && let Ok(name) = fs::read_to_string(path.join("model_name"))
                && let Some(pct) = number(&path, "capacity").filter(|v| *v <= 100)
            {
                out.bluetooth.push((name.trim().to_owned(), pct as u8));
            }
        } else if kind.trim() == "Battery" && out.battery_pct.is_none() {
            out.battery_pct = number(&path, "capacity")
                .filter(|v| *v <= 100)
                .map(|v| v as u8);
            out.charging = fs::read_to_string(path.join("status"))
                .ok()
                .map(|s| s.trim() == "Charging");
            out.cycles = number(&path, "cycle_count").and_then(|v| v.try_into().ok());
            let volts = number(&path, "voltage_now").map(|v| v as f32 / 1e6);
            out.battery_watts = magnitude(&path, "power_now")
                .or_else(|| Some(magnitude(&path, "current_now")? * volts?));
            out.battery_health_pct = ["energy", "charge"].into_iter().find_map(|k| {
                percent(
                    number(&path, &format!("{k}_full"))?,
                    number(&path, &format!("{k}_full_design"))?,
                )
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fans_are_found_beside_or_behind_their_monitor() -> std::io::Result<()> {
        let monitors = tempfile::tempdir()?;
        let beside = monitors.path().join("hwmon0");
        let behind = monitors.path().join("hwmon1/device");
        for folder in [&beside, &behind] {
            fs::create_dir_all(folder)?;
        }
        assert_eq!(fastest_fan(monitors.path()), None);
        fs::write(beside.join("fan1_input"), "1200\n")?;
        assert_eq!(fastest_fan(monitors.path()), Some(1200));
        fs::write(behind.join("fan2_input"), "5400\n")?;
        fs::write(behind.join("fan2_max"), "5900\n")?;
        assert_eq!(fastest_fan(monitors.path()), Some(5400));
        Ok(())
    }
}

use heft_core::resources::ResourceDetails;
use std::{fs, path::Path};

pub(super) fn sample(_: &mut ResourceDetails) -> (Option<[u64; 3]>, Option<[u64; 2]>) {
    (cpu_ticks(), disks())
}

fn cpu_ticks() -> Option<[u64; 3]> {
    let stat = fs::read_to_string("/proc/stat").ok()?;
    let mut fields = stat.lines().next()?.split_whitespace().skip(1);
    let mut next = || fields.next()?.parse::<u64>().ok();
    let user = next()? + next()?;
    let system = next()?;
    let idle = next()? + next()?;
    let interrupts = next()? + next()?;
    let steal = next().unwrap_or_default();
    Some([user, system + interrupts + steal, idle])
}

fn disks() -> Option<[u64; 2]> {
    let stats = fs::read_to_string("/proc/diskstats").ok()?;
    let mut total = None;
    for line in stats.lines() {
        let mut fields = line.split_whitespace();
        let name = fields.nth(2)?;
        if !Path::new("/sys/block").join(name).join("device").exists() {
            continue;
        }
        let read = fields.nth(2)?.parse::<u64>().ok()?;
        let written = fields.nth(3)?.parse::<u64>().ok()?;
        let bytes = total.get_or_insert([0, 0]);
        bytes[0] += read * 512;
        bytes[1] += written * 512;
    }
    total
}

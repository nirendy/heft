use super::super::sysctl_bytes;
use heft_core::resources::ResourceDetails;
use std::sync::OnceLock;
unsafe extern "C" {
    fn mach_host_self() -> libc::host_t;
}

pub(super) fn sample(out: &mut ResourceDetails) -> (Option<[u64; 3]>, Option<[u64; 2]>) {
    static HOST: OnceLock<libc::host_t> = OnceLock::new();
    let host = *HOST.get_or_init(|| unsafe { mach_host_self() });
    static EFFICIENCY: OnceLock<Option<usize>> = OnceLock::new();
    out.efficiency_cores = *EFFICIENCY.get_or_init(|| {
        let name = sysctl_bytes(c"hw.perflevel1.name")?;
        if !name.starts_with(b"Efficiency") {
            return None;
        }
        let bytes = sysctl_bytes(c"hw.perflevel1.logicalcpu")?;
        Some(u32::from_ne_bytes(bytes.try_into().ok()?) as usize)
    });
    out.memory_free_pct = sysctl_bytes(c"kern.memorystatus_level")
        .and_then(|bytes| bytes.try_into().ok())
        .map(u32::from_ne_bytes)
        .filter(|value| *value <= 100)
        .map(|value| value as u8);
    let mut vm = std::mem::MaybeUninit::<libc::vm_statistics64>::zeroed();
    let mut count = libc::HOST_VM_INFO64_COUNT;
    let result = unsafe {
        libc::host_statistics64(
            host,
            libc::HOST_VM_INFO64,
            vm.as_mut_ptr().cast(),
            &mut count,
        )
    };
    if result == 0 && count == libc::HOST_VM_INFO64_COUNT {
        let stats = unsafe { vm.assume_init() };
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if page > 0 {
            out.wired_bytes = Some(stats.wire_count as u64 * page as u64);
            out.compressed_bytes = Some(stats.compressor_page_count as u64 * page as u64);
        }
    }
    let mut ticks = [0u32; 4];
    let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
    let result = unsafe {
        libc::host_statistics(
            host,
            libc::HOST_CPU_LOAD_INFO,
            ticks.as_mut_ptr().cast(),
            &mut count,
        )
    };
    let [user, system, idle, nice] = ticks.map(u64::from);
    (
        (result == 0 && count == 4).then_some([user + nice, system, idle]),
        super::super::hardware::disks(),
    )
}

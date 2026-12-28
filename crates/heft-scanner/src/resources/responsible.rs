use heft_core::resources::{ProcessInfo, app_holding};
use std::sync::{Arc, OnceLock};
use sysinfo::{Pid, System};

type FindResponsible = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;

fn responsible_pid(pid: u32) -> Option<u32> {
    static FIND: OnceLock<Option<FindResponsible>> = OnceLock::new();
    let find = (*FIND.get_or_init(|| {
        let name = c"responsibility_get_pid_responsible_for_pid";
        let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        (!found.is_null())
            .then(|| unsafe { std::mem::transmute::<*mut libc::c_void, FindResponsible>(found) })
    }))?;
    let found = unsafe { find(pid as libc::pid_t) };
    u32::try_from(found).ok().filter(|found| *found != pid)
}

pub(super) fn app_served_by(process: &ProcessInfo, system: &System) -> Option<Arc<str>> {
    let exe = process.exe.as_deref()?;
    if !exe.contains(".xpc/") || app_holding(exe).is_some() {
        return None;
    }
    let app = system.process(Pid::from_u32(responsible_pid(process.pid)?))?;
    app_holding(&app.exe()?.to_string_lossy()).map(Arc::from)
}

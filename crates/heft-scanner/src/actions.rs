use heft_core::format::format_bytes;
use heft_core::resources::ProcessInfo;
use heft_core::safety::{SafetyVerdict, evaluate_path_safety, evaluate_process_safety};
use std::fs;
use std::path::Path;
use sysinfo::{Pid, Signal, System};

#[derive(Debug, Clone)]
pub struct ActionOutcome {
    pub ok: bool,
    pub message: String,
    pub freed_bytes: u64,
}

pub fn delete_paths(paths: &[String], permanent: bool) -> ActionOutcome {
    let home = dirs::home_dir().map(|p| p.to_string_lossy().into_owned());
    let home_ref = home.as_deref();

    for path in paths {
        if let SafetyVerdict::Protected(reason) = evaluate_path_safety(path, home_ref) {
            return ActionOutcome {
                ok: false,
                message: format!("Blocked protected path '{path}': {reason}"),
                freed_bytes: 0,
            };
        }
    }

    let mut freed = 0u64;
    let mut removed_count = 0usize;
    let mut errors = Vec::new();

    for path in paths {
        let p = Path::new(path);
        if !p.exists() && fs::symlink_metadata(p).is_err() {
            continue;
        }
        let approx_bytes = path_byte_estimate(p);
        let res = if permanent {
            if p.is_dir() && !p.is_symlink() {
                fs::remove_dir_all(p)
            } else {
                fs::remove_file(p)
            }
            .map_err(|e| e.to_string())
        } else {
            trash::delete(p).map_err(|e| e.to_string())
        };

        match res {
            Ok(()) => {
                freed = freed.saturating_add(approx_bytes);
                removed_count += 1;
            }
            Err(err) => errors.push(format!("{path}: {err}")),
        }
    }

    if errors.is_empty() {
        let verb = if permanent {
            "Deleted"
        } else {
            "Moved to Trash"
        };
        ActionOutcome {
            ok: true,
            message: format!("{verb} {removed_count} item(s) (~{})", format_bytes(freed)),
            freed_bytes: freed,
        }
    } else {
        ActionOutcome {
            ok: false,
            message: format!(
                "Removed {removed_count} item(s), {} failed: {}",
                errors.len(),
                errors.join("; ")
            ),
            freed_bytes: freed,
        }
    }
}

fn path_byte_estimate(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if let Ok(m) = fs::symlink_metadata(&p) {
                if m.is_file() {
                    total = total.saturating_add(m.len());
                } else if m.is_dir() && !m.is_symlink() {
                    stack.push(p);
                }
            }
        }
    }
    total
}

pub fn signal_process(pid: u32, force: bool) -> ActionOutcome {
    let mut sys = match System::new() {
        Ok(sys) => sys,
        Err(error) => {
            return ActionOutcome {
                ok: false,
                message: error.to_string(),
                freed_bytes: 0,
            };
        }
    };
    sys.refresh_processes(
        sysinfo::ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
        true,
    );
    let Some(proc) = sys.process(Pid::from_u32(pid)) else {
        return ActionOutcome {
            ok: false,
            message: format!("Process PID {pid} not found"),
            freed_bytes: 0,
        };
    };

    let info = ProcessInfo {
        pid,
        ppid: proc.parent().map(|p| p.as_u32()),
        name: proc.name().to_string_lossy().into_owned(),
        exe: proc.exe().map(|p| p.to_string_lossy().into_owned()),
        cwd: proc.cwd().map(|p| p.to_string_lossy().into_owned()),
        cpu_pct: proc.cpu_usage(),
        rss_bytes: proc.memory(),
        footprint_bytes: None,
        status: format!("{:?}", proc.status()),
        user: proc.user_id().map(|u| u.to_string()),
    };

    if let SafetyVerdict::Protected(reason) = evaluate_process_safety(&info) {
        return ActionOutcome {
            ok: false,
            message: format!("Blocked signaling PID {pid}: {reason}"),
            freed_bytes: 0,
        };
    }

    let sig = if force { Signal::Kill } else { Signal::Term };
    if proc.kill_with(sig).unwrap_or(false) {
        ActionOutcome {
            ok: true,
            message: format!(
                "Sent {} to {} (PID {pid})",
                if force { "SIGKILL" } else { "SIGTERM" },
                info.name
            ),
            freed_bytes: 0,
        }
    } else {
        ActionOutcome {
            ok: false,
            message: format!("Failed to signal PID {pid} (permission denied or exited)"),
            freed_bytes: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_delete_blocks_protected_path() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("sample");
        fs::write(&target, b"keep").unwrap();
        let ambiguous = dir.path().join(".").join("sample");
        let out = delete_paths(&[ambiguous.to_string_lossy().into_owned()], true);
        assert!(!out.ok);
        assert_eq!(fs::read(target).unwrap(), b"keep");
    }

    #[test]
    fn test_delete_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("junk.tmp");
        fs::write(&file, vec![1u8; 2048]).unwrap();
        let out = delete_paths(&[file.to_string_lossy().into_owned()], true);
        assert!(out.ok);
        assert!(!file.exists());
        assert_eq!(out.freed_bytes, 2048);
    }
}

use crate::format::normalize_path;
use crate::resources::ProcessInfo;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyVerdict {
    Protected(Protection),
    Caution(Caution),
    Safe,
}

impl SafetyVerdict {
    pub fn is_protected(&self) -> bool {
        matches!(self, SafetyVerdict::Protected(_))
    }

    pub fn is_caution(&self) -> bool {
        matches!(self, SafetyVerdict::Caution(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protection {
    AmbiguousPath,
    SystemRoot,
    HomeDirectory,
    SystemPath,
    RootProcess,
    SystemProcess,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Caution {
    SharedSoftware,
    PrivateData,
    PersonalFiles,
    NotRegenerable,
    PrivilegedProcess,
}

const PROTECTED_ROOTS: &[&str] = &[
    "/",
    "/System",
    "/usr",
    "/bin",
    "/sbin",
    "/etc",
    "/var",
    "/dev",
    "/proc",
    "/sys",
    "/boot",
    "/lib",
    "/lib64",
    "/Library",
    "/Applications",
    "/Users",
    "/home",
    "/Volumes",
    "/private",
];

const PROTECTED_SYSTEM_PREFIXES: &[&str] = &[
    "/System/",
    "/usr/",
    "/bin/",
    "/sbin/",
    "/etc/",
    "/dev/",
    "/proc/",
    "/sys/",
    "/boot/",
    "/lib/",
    "/lib64/",
    "/private/var/db/",
];

pub fn evaluate_path_safety(raw_path: &str, home: Option<&str>) -> SafetyVerdict {
    let supplied = std::path::Path::new(raw_path);
    if !supplied.is_absolute() || raw_path.split('/').any(|part| matches!(part, "." | "..")) {
        return SafetyVerdict::Protected(Protection::AmbiguousPath);
    }
    let path = normalize_path(raw_path);
    if PROTECTED_ROOTS.contains(&path.as_str()) {
        return SafetyVerdict::Protected(Protection::SystemRoot);
    }

    if let Some(h) = home {
        let h_norm = normalize_path(h);
        if path == h_norm {
            return SafetyVerdict::Protected(Protection::HomeDirectory);
        }
    }

    for prefix in PROTECTED_SYSTEM_PREFIXES {
        if path.starts_with(prefix) {
            return SafetyVerdict::Protected(Protection::SystemPath);
        }
    }

    if path.starts_with("/Applications/") || path.starts_with("/Library/") {
        return SafetyVerdict::Caution(Caution::SharedSoftware);
    }

    if let Some(h) = home {
        let h_norm = normalize_path(h);
        if let Some(rel) = path.strip_prefix(&h_norm).and_then(|r| r.strip_prefix('/')) {
            if rel.starts_with(".ssh")
                || rel.starts_with(".gnupg")
                || rel.starts_with(".config")
                || rel == "Library"
                || rel.starts_with("Library/Preferences")
                || rel.starts_with("Library/Keychains")
                || rel.starts_with("Library/Mail")
                || rel.starts_with("Library/Messages")
            {
                return SafetyVerdict::Caution(Caution::PrivateData);
            }
            if rel.starts_with("Documents")
                || rel.starts_with("Desktop")
                || rel.starts_with("Pictures")
            {
                return SafetyVerdict::Caution(Caution::PersonalFiles);
            }
        }
    }

    SafetyVerdict::Safe
}

const PROTECTED_PROCESS_NAMES: &[&str] = &[
    "kernel_task",
    "launchd",
    "systemd",
    "init",
    "WindowServer",
    "loginwindow",
    "sshd",
    "dbus-daemon",
];

pub fn evaluate_process_safety(proc: &ProcessInfo) -> SafetyVerdict {
    process_verdict(proc.pid, &proc.name, proc.user.as_deref())
}

pub fn process_verdict(pid: u32, name: &str, user: Option<&str>) -> SafetyVerdict {
    const LAST_SYSTEM_PID: u32 = 1;
    const LOW_PID_LIMIT: u32 = 100;
    if pid <= LAST_SYSTEM_PID {
        return SafetyVerdict::Protected(Protection::RootProcess);
    }

    for protected in PROTECTED_PROCESS_NAMES {
        if name.eq_ignore_ascii_case(protected) {
            return SafetyVerdict::Protected(Protection::SystemProcess);
        }
    }
    if matches!(user, Some("root" | "0")) || pid < LOW_PID_LIMIT {
        return SafetyVerdict::Caution(Caution::PrivilegedProcess);
    }
    SafetyVerdict::Safe
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_ambiguous_cleanup_paths() {
        for path in ["relative", "/tmp/../etc", "/Users/example/."] {
            assert!(evaluate_path_safety(path, None).is_protected());
        }
    }

    #[test]
    fn test_path_safety() {
        assert!(evaluate_path_safety("/", Some("/Users/example")).is_protected());
        assert!(evaluate_path_safety("/Users/example", Some("/Users/example")).is_protected());
        assert!(evaluate_path_safety("/System/Library", Some("/Users/example")).is_protected());
        assert!(
            evaluate_path_safety("/Users/example/.ssh/id_ed25519", Some("/Users/example"))
                .is_caution()
        );
        assert_eq!(
            evaluate_path_safety("/Users/example/repos/heft/target", Some("/Users/example")),
            SafetyVerdict::Safe
        );
    }
}

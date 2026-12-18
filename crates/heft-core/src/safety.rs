use crate::format::normalize_path;
use crate::resources::ProcessInfo;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyVerdict {
    Protected(String),
    Caution(String),
    Safe,
}

impl SafetyVerdict {
    pub fn is_protected(&self) -> bool {
        matches!(self, SafetyVerdict::Protected(_))
    }

    pub fn is_caution(&self) -> bool {
        matches!(self, SafetyVerdict::Caution(_))
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            SafetyVerdict::Protected(r) | SafetyVerdict::Caution(r) => Some(r.as_str()),
            SafetyVerdict::Safe => None,
        }
    }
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
        return SafetyVerdict::Protected("Choose an absolute path without dot segments".into());
    }
    let path = normalize_path(raw_path);
    if PROTECTED_ROOTS.contains(&path.as_str()) {
        return SafetyVerdict::Protected(format!(
            "Essential system root '{path}' cannot be removed"
        ));
    }

    if let Some(h) = home {
        let h_norm = normalize_path(h);
        if path == h_norm {
            return SafetyVerdict::Protected("Home directory itself cannot be removed".into());
        }
    }

    for prefix in PROTECTED_SYSTEM_PREFIXES {
        if path.starts_with(prefix) {
            return SafetyVerdict::Protected(format!("System path '{path}' is protected"));
        }
    }

    if path.starts_with("/Applications/") || path.starts_with("/Library/") {
        return SafetyVerdict::Caution(
            "System application or shared library folder — verify before removing".into(),
        );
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
                return SafetyVerdict::Caution(
                    "Contains credentials, app settings, or personal databases".into(),
                );
            }
            if rel.starts_with("Documents")
                || rel.starts_with("Desktop")
                || rel.starts_with("Pictures")
            {
                return SafetyVerdict::Caution(
                    "Personal user files — review contents first".into(),
                );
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
    if proc.pid <= 1 {
        return SafetyVerdict::Protected(format!("PID {} is the system root process", proc.pid));
    }
    let lower = proc.name.to_lowercase();
    for protected in PROTECTED_PROCESS_NAMES {
        if lower == protected.to_lowercase() {
            return SafetyVerdict::Protected(format!(
                "Core system process '{}' is protected",
                proc.name
            ));
        }
    }
    if proc.user.as_deref() == Some("root") || proc.pid < 100 {
        return SafetyVerdict::Caution(
            "Privileged or low-PID daemon — terminating may affect system stability".into(),
        );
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

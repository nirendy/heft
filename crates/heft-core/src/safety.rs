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
    LibraryFolder,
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
    "/private/etc",
    "/private/var",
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
    "/private/etc/",
    "/private/var/db/",
];

const APP_DATA_FOLDERS: &[&str] = &[
    "Library/Application Support",
    "Library/Containers",
    "Library/Group Containers",
];

const CLOUD_FOLDERS: &[&str] = &["Library/Mobile Documents", "Library/CloudStorage"];

const PRIVATE_FOLDERS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".config",
    "Library/Preferences",
    "Library/Keychains",
    "Library/Mail",
    "Library/Messages",
];

const PERSONAL_FOLDERS: &[&str] = &["Documents", "Desktop", "Pictures", "Movies", "Music"];

const CACHE_FOLDERS: &[&str] = &["Cache", "Caches", "Code Cache", "GPUCache"];

fn is_within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn evaluate_home_path(rel: &str) -> SafetyVerdict {
    let is_one_of = |folders: &[&str]| folders.contains(&rel);
    let inside_any = |folders: &[&str]| folders.iter().any(|folder| is_within(rel, folder));
    if rel == "Library" || is_one_of(APP_DATA_FOLDERS) || is_one_of(CLOUD_FOLDERS) {
        return SafetyVerdict::Protected(Protection::LibraryFolder);
    }
    if inside_any(CLOUD_FOLDERS) || inside_any(PERSONAL_FOLDERS) {
        return SafetyVerdict::Caution(Caution::PersonalFiles);
    }
    let is_cache = rel.split('/').any(|name| CACHE_FOLDERS.contains(&name));
    if inside_any(PRIVATE_FOLDERS) || (inside_any(APP_DATA_FOLDERS) && !is_cache) {
        return SafetyVerdict::Caution(Caution::PrivateData);
    }
    SafetyVerdict::Safe
}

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
            return evaluate_home_path(rel);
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
    fn personal_and_app_data_never_count_as_safe() {
        let verdict = |rel: &str| {
            evaluate_path_safety(&format!("/Users/example/{rel}"), Some("/Users/example"))
        };
        for rel in [
            "Library",
            "Library/Application Support",
            "Library/Containers",
            "Library/Group Containers",
            "Library/Mobile Documents",
            "Library/CloudStorage",
        ] {
            assert!(verdict(rel).is_protected(), "{rel}");
        }
        for rel in [
            "Library/Mobile Documents/com~apple~CloudDocs/taxes.pdf",
            "Library/CloudStorage/Drive/report",
            "Library/Application Support/App/data.db",
            "Library/Containers/com.example/Data/notes",
            "Documents/report.pdf",
            ".ssh/id_ed25519",
        ] {
            assert!(verdict(rel).is_caution(), "{rel}");
        }
        for rel in [
            "Library/Caches/com.example",
            "Library/Application Support/App/Code Cache",
            "Library/Containers/com.example/Data/Library/Caches",
            "Documents-old/target",
            "repos/app/target",
        ] {
            assert_eq!(verdict(rel), SafetyVerdict::Safe, "{rel}");
        }
        assert!(evaluate_path_safety("/private/etc/hosts", None).is_protected());
        assert!(evaluate_path_safety("/private/etc", None).is_protected());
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

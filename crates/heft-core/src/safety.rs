use crate::resources::ProcessInfo;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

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
    SharedFolder,
    MountPoint,
    SystemPath,
    RootProcess,
    SystemProcess,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Caution {
    SharedSoftware,
    NotRegenerable,
    PrivilegedProcess,
}

pub fn is_exact_path(raw_path: &str) -> bool {
    Path::new(raw_path).is_absolute() && !raw_path.split('/').any(|part| matches!(part, "." | ".."))
}

pub fn is_file_name(name: &str) -> bool {
    !name.trim().is_empty() && !matches!(name, "." | "..") && !name.contains(['/', '\0'])
}

pub fn path_protection(raw_path: &str, home: Option<&str>) -> Option<Protection> {
    let supplied = Path::new(raw_path);
    if !is_exact_path(raw_path) {
        return Some(Protection::AmbiguousPath);
    }
    if home.is_some_and(|home| Path::new(home).starts_with(supplied)) {
        return Some(Protection::HomeDirectory);
    }
    let names = supplied
        .components()
        .filter(|part| matches!(part, Component::Normal(_)));
    (names.count() < 2).then_some(Protection::SystemRoot)
}

pub fn evaluate_process_safety(proc: &ProcessInfo) -> SafetyVerdict {
    process_verdict(proc.pid, proc.ppid, proc.user.as_deref())
}

pub fn process_verdict(pid: u32, parent: Option<u32>, user: Option<&str>) -> SafetyVerdict {
    const FIRST_PROCESS: u32 = 1;
    if pid <= FIRST_PROCESS {
        return SafetyVerdict::Protected(Protection::RootProcess);
    }
    if !matches!(user, Some("root" | "0")) {
        return SafetyVerdict::Safe;
    }
    if parent.is_some_and(|parent| parent <= FIRST_PROCESS) {
        SafetyVerdict::Protected(Protection::SystemProcess)
    } else {
        SafetyVerdict::Caution(Caution::PrivilegedProcess)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_that_are_not_exact_are_refused() {
        for path in ["relative", "/tmp/../etc", "/Users/example/."] {
            let refused = path_protection(path, None);
            assert_eq!(refused, Some(Protection::AmbiguousPath));
        }
    }

    #[test]
    fn a_name_stays_inside_its_folder() {
        for name in ["", "  ", ".", "..", "a/b", "/", "nul\0"] {
            assert!(!is_file_name(name), "{name:?}");
        }
        for name in ["a", ".hidden", "with space ", "...", "שלום"] {
            assert!(is_file_name(name), "{name:?}");
        }
    }

    #[test]
    fn top_folders_and_everything_that_holds_home_are_protected() {
        for home in ["/Users/example", "/home/example", "/srv/homes/a/example"] {
            for path in ["/", "/usr", "/anything", home] {
                assert!(path_protection(path, Some(home)).is_some(), "{path}");
            }
            let parent = home.rsplit_once('/').unwrap().0;
            let holds_home = path_protection(parent, Some(home));
            assert_eq!(holds_home, Some(Protection::HomeDirectory));
            assert_eq!(path_protection(&format!("{home}/a"), Some(home)), None);
            assert_eq!(path_protection("/opt/tool", Some(home)), None);
        }
    }

    #[test]
    fn services_are_told_apart_by_owner_and_parent() {
        let verdict = |pid, parent, user| process_verdict(pid, Some(parent), Some(user));
        assert!(verdict(1, 0, "root").is_protected());
        assert!(verdict(300, 1, "root").is_protected());
        assert!(verdict(900, 300, "root").is_caution());
        assert_eq!(verdict(900, 1, "example"), SafetyVerdict::Safe);
    }
}

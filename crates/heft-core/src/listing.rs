use crate::tree::FileIdentity;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Folder,
    File,
    Link { to_folder: bool },
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub path: String,
    pub name: String,
    pub kind: EntryKind,
    pub bytes: u64,
    #[serde(default)]
    pub modified: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessed: Option<i64>,
    pub identity: Option<FileIdentity>,
}

impl Entry {
    pub fn is_hidden(&self) -> bool {
        self.name.starts_with('.')
    }

    pub fn is_app(&self) -> bool {
        self.kind == EntryKind::Folder && self.name.ends_with(".app")
    }

    pub fn leads_to_folder(&self) -> bool {
        matches!(
            self.kind,
            EntryKind::Folder | EntryKind::Link { to_folder: true }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListTarget {
    Folder(String),
    Paths(Vec<String>),
}

pub type ListOutcome = Result<Vec<Entry>, ListError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListError {
    NotFound,
    Denied,
    NotAFolder,
    Unavailable,
    System(String),
}

impl From<std::io::Error> for ListError {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::NotFound => Self::NotFound,
            std::io::ErrorKind::PermissionDenied => Self::Denied,
            std::io::ErrorKind::NotADirectory => Self::NotAFolder,
            _ => Self::System(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_dates_decode_older_agent_entries() {
        let mut old =
            serde_json::json!({"path":"/a","name":"a","kind":"file","bytes":1,"modified":1234});
        let entry: Entry = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(entry.modified, 1234);
        assert_eq!((entry.created, entry.accessed), (None, None));
        old.as_object_mut().unwrap().remove("modified");
        assert_eq!(serde_json::from_value::<Entry>(old).unwrap().modified, 0);
    }
}

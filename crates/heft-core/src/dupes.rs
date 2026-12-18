use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub hash: String,
    pub file_size: u64,
    pub wasted_bytes: u64,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DuplicateReport {
    pub root_path: String,
    pub min_size: u64,
    pub files_scanned: u64,
    pub files_hashed: u64,
    pub total_wasted_bytes: u64,
    pub groups: Vec<DuplicateGroup>,
}

use crate::safety::SafetyVerdict;
use crate::tree::NodeId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleanableFinding {
    pub node_id: NodeId,
    pub path: String,
    pub category: String,
    pub description: String,
    pub bytes: u64,
    pub safety: SafetyVerdict,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub notes: BTreeMap<String, String>,
}

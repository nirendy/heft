use crate::dupes::DuplicateReport;
use crate::resources::{HostInfo, TelemetrySnapshot};
use crate::tree::DiskTree;
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum AgentRequest {
    Hello,
    ScanDisk {
        path: String,
        #[serde(default = "default_max_depth")]
        max_depth: usize,
        #[serde(default = "default_true")]
        include_hidden: bool,
    },
    Telemetry,
    FindDupes {
        path: String,
        #[serde(default = "default_min_dupe_size")]
        min_size: u64,
    },
    DeletePaths {
        paths: Vec<String>,
        permanent: bool,
    },
    SignalProcess {
        pid: u32,
        force: bool,
    },
}

fn default_max_depth() -> usize {
    64
}

fn default_true() -> bool {
    true
}

fn default_min_dupe_size() -> u64 {
    64 * 1024
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum AgentEvent {
    HelloAck {
        version: u32,
        host: HostInfo,
    },
    ScanProgress {
        files: u64,
        bytes: u64,
        current_path: String,
    },
    ScanComplete {
        tree: DiskTree,
        elapsed_ms: u64,
    },
    Telemetry {
        snapshot: TelemetrySnapshot,
    },
    DupeComplete {
        report: DuplicateReport,
    },
    ActionResult {
        ok: bool,
        message: String,
        freed_bytes: u64,
    },
    Error {
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_protocol_round_trip() {
        let req = AgentRequest::ScanDisk {
            path: "/Users/example".into(),
            max_depth: 32,
            include_hidden: true,
        };
        let json = serde_json::to_string(&req).unwrap();
        let decoded: AgentRequest = serde_json::from_str(&json).unwrap();
        match decoded {
            AgentRequest::ScanDisk {
                path, max_depth, ..
            } => {
                assert_eq!(path, "/Users/example");
                assert_eq!(max_depth, 32);
            }
            _ => panic!("wrong variant"),
        }
    }
}

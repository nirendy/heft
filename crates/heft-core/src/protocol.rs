use crate::action::{Action, ActionOutcome, CopiedAmount};
use crate::dupes::DuplicateReport;
use crate::listing::{ListOutcome, ListTarget};
use crate::resources::{HostInfo, TelemetryDetail, TelemetrySnapshot};
use crate::tree::DiskTree;
use serde::{Deserialize, Serialize};

pub const AGENT_VERSION: &str = concat!("heft-agent ", env!("CARGO_PKG_VERSION"));

pub const PROTOCOL_VERSION: u32 = 3;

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
    Telemetry {
        #[serde(default)]
        detail: TelemetryDetail,
    },
    FindDupes {
        path: String,
        #[serde(default = "default_min_dupe_size")]
        min_size: u64,
    },
    Execute {
        action: Action,
    },
    List {
        target: ListTarget,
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
    ActionProgress {
        amount: CopiedAmount,
    },
    ActionResult {
        outcome: ActionOutcome,
    },
    Listed {
        outcome: ListOutcome,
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

        let mut result = serde_json::json!({
            "type": "ActionResult", "outcome": {"Ok": {"placed": {
                "change": "moved", "cancelled": false,
                "placed": [
                    {"from": "/a", "to": "/disk/a", "copied": true, "original_left": false},
                    {"from": "/b", "to": "/disk/b", "copied": true, "original_left": true}
                ],
                "failures": [{"path": "/b/child", "problem": "original_left"}]
            }}}
        });
        let event: AgentEvent = serde_json::from_value(result.clone()).unwrap();
        assert_eq!(serde_json::to_value(&event).unwrap(), result);
        let AgentEvent::ActionResult {
            outcome: Ok(crate::action::ActionReport::Placed(report)),
        } = event
        else {
            panic!("expected placements");
        };
        assert_eq!(report.completed(), 1);
        let batch = &mut result["outcome"]["Ok"]["placed"];
        batch["placed"][0]["original_left"] = true.into();
        batch["failures"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"path": "/a", "problem": "original_left"}));
        assert!(serde_json::from_value::<AgentEvent>(result.clone()).is_ok());
        result["outcome"]["Ok"]["placed"]["placed"][1]["copied"] = false.into();
        assert!(serde_json::from_value::<AgentEvent>(result).is_err());
    }
}

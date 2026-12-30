use crate::action::{Action, ActionOutcome};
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview: Option<DiskTree>,
    },
    ScanComplete {
        tree: DiskTree,
        elapsed_ms: u64,
    },
    Telemetry {
        snapshot: Box<TelemetrySnapshot>,
    },
    DupeComplete {
        report: DuplicateReport,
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
    fn older_agents_can_omit_resource_details() {
        let mut sample = TelemetrySnapshot::default();
        sample
            .processes
            .push(crate::resources::ProcessInfo::default());
        let msg = AgentEvent::Telemetry {
            snapshot: Box::new(sample),
        };
        let mut json = serde_json::to_value(msg).unwrap();
        let fields = json["snapshot"].as_object_mut().unwrap();
        fields.remove("details").unwrap();
        fields.remove("hardware").unwrap();
        let AgentEvent::Telemetry { snapshot } = serde_json::from_value(json).unwrap() else {
            panic!("expected telemetry");
        };
        assert_eq!(snapshot.details, Default::default());
        assert_eq!(snapshot.hardware, Default::default());
        assert_eq!(snapshot.processes[0].disk_bytes_per_sec, None);
    }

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

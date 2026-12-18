use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostKind {
    Local,
    Ssh {
        target: String,
        #[serde(default)]
        user: Option<String>,
        #[serde(default)]
        port: Option<u16>,
        #[serde(default)]
        identity_file: Option<PathBuf>,
        #[serde(default = "default_remote_path")]
        default_path: String,
    },
}

fn default_remote_path() -> String {
    "~".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostProfile {
    pub id: String,
    pub label: String,
    pub kind: HostKind,
    #[serde(default)]
    pub from_ssh_config: bool,
}

impl HostProfile {
    pub fn local() -> Self {
        Self {
            id: "local".to_string(),
            label: "Local Machine".to_string(),
            kind: HostKind::Local,
            from_ssh_config: false,
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self.kind, HostKind::Ssh { .. })
    }

    pub fn default_scan_path(&self) -> String {
        match &self.kind {
            HostKind::Local => dirs::home_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| "/".to_string()),
            HostKind::Ssh { default_path, .. } => default_path.clone(),
        }
    }
}

pub fn default_hosts_path() -> PathBuf {
    heft_config::directory().join("hosts.yaml")
}

pub fn parse_ssh_config(text: &str) -> Vec<HostProfile> {
    let mut hosts = Vec::new();
    let mut seen = HashSet::new();

    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        if key.eq_ignore_ascii_case("Host") {
            for alias in parts {
                if alias.contains('*')
                    || alias.contains('?')
                    || alias.starts_with('!')
                    || matches!(
                        alias.to_lowercase().as_str(),
                        "github.com"
                            | "ssh.github.com"
                            | "gist.github.com"
                            | "gitlab.com"
                            | "bitbucket.org"
                    )
                {
                    continue;
                }
                if seen.insert(alias.to_string()) {
                    hosts.push(HostProfile {
                        id: format!("ssh:{alias}"),
                        label: alias.to_string(),
                        kind: HostKind::Ssh {
                            target: alias.to_string(),
                            user: None,
                            port: None,
                            identity_file: None,
                            default_path: "~".to_string(),
                        },
                        from_ssh_config: true,
                    });
                }
            }
        }
    }

    hosts
}

pub fn discover_ssh_config_hosts() -> Vec<HostProfile> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let path = home.join(".ssh").join("config");
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_ssh_config(&text)
}

pub fn load_hosts(custom_path: &Path) -> Vec<HostProfile> {
    load_hosts_with_discovery(custom_path, true)
}

pub fn load_hosts_with_discovery(custom_path: &Path, discover_ssh: bool) -> Vec<HostProfile> {
    let mut out = vec![HostProfile::local()];
    let mut seen: HashSet<String> = HashSet::from(["local".to_string()]);

    if custom_path.exists()
        && let Ok(text) = std::fs::read_to_string(custom_path)
        && let Ok(saved) = serde_yaml_ng::from_str::<Vec<HostProfile>>(&text)
    {
        for h in saved {
            if seen.insert(h.id.clone()) {
                out.push(h);
            }
        }
    }

    if discover_ssh {
        for ssh_host in discover_ssh_config_hosts() {
            if seen.insert(ssh_host.id.clone()) {
                out.push(ssh_host);
            }
        }
    }

    out
}

pub fn save_custom_hosts(custom_path: &Path, hosts: &[HostProfile]) -> anyhow::Result<()> {
    let custom: Vec<&HostProfile> = hosts
        .iter()
        .filter(|h| h.id != "local" && !h.from_ssh_config)
        .collect();
    heft_config::save(custom_path, &custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_ssh_config() {
        let cfg = r#"
# Comment
Host demo-host demo-worker
    User example

Host *.internal
    User ops

Host github.com
    User git

Host prod-db
    HostName 192.0.2.5
"#;
        let hosts = parse_ssh_config(cfg);
        let labels: Vec<&str> = hosts.iter().map(|h| h.label.as_str()).collect();
        assert_eq!(labels, vec!["demo-host", "demo-worker", "prod-db"]);
    }
}

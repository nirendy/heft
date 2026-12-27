use crate::types::{
    DeriveRule, DimensionDef, DimensionPolicy, LensConfig, LensFilter, LensRoute, LensViewDef,
    ResourceKind,
};
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub fn starter_config(home: impl Into<String>) -> LensConfig {
    let home = home.into();
    let dimensions = vec![
        DimensionDef {
            dimension: "Material".into(),
            policy: DimensionPolicy {
                question: "What kind of data is this?".into(),
                resources: vec![ResourceKind::Disk],
                manual: false,
                highlight_mark: None,
            },
            marks: BTreeMap::from([
                (
                    "Build Artifacts".into(),
                    vec![
                        "**/target/**".into(),
                        "**/node_modules/**".into(),
                        "**/.next/**".into(),
                        "**/.nuxt/**".into(),
                        "**/__pycache__/**".into(),
                        "**/.pytest_cache/**".into(),
                        "~/Library/Developer/Xcode/DerivedData/**".into(),
                    ],
                ),
                (
                    "Caches".into(),
                    vec![
                        "~/Library/Caches/**".into(),
                        "~/.cache/**".into(),
                        "~/Library/Logs/**".into(),
                        "~/.npm/**".into(),
                        "~/.cargo/registry/**".into(),
                        "~/.cargo/git/**".into(),
                    ],
                ),
                (
                    "Source Code".into(),
                    vec![
                        "~/repos/**".into(),
                        "~/Projects/**".into(),
                        "~/src/**".into(),
                    ],
                ),
                (
                    "Media".into(),
                    vec![
                        "~/Pictures/**".into(),
                        "~/Movies/**".into(),
                        "~/Music/**".into(),
                    ],
                ),
                (
                    "Documents".into(),
                    vec!["~/Documents/**".into(), "~/Desktop/**".into()],
                ),
                ("Downloads".into(), vec!["~/Downloads/**".into()]),
            ]),
            each: vec![],
            derive: None,
        },
        DimensionDef {
            dimension: "Tool".into(),
            policy: DimensionPolicy {
                question: "Which tool or runtime owns it?".into(),
                resources: vec![ResourceKind::Disk, ResourceKind::Cpu, ResourceKind::Memory],
                manual: false,
                highlight_mark: None,
            },
            marks: BTreeMap::from([
                (
                    "Rust".into(),
                    vec![
                        "~/.cargo/**".into(),
                        "~/.rustup/**".into(),
                        "**/target/**".into(),
                        "**/rustc*".into(),
                        "**/cargo*".into(),
                        "**/rust-analyzer*".into(),
                    ],
                ),
                (
                    "Node".into(),
                    vec![
                        "**/node_modules/**".into(),
                        "**/.npm/**".into(),
                        "~/.nvm/**".into(),
                        "~/.pnpm-store/**".into(),
                        "**/node".into(),
                    ],
                ),
                (
                    "Python".into(),
                    vec![
                        "**/.venv/**".into(),
                        "**/__pycache__/**".into(),
                        "**/python*".into(),
                        "**/uv*".into(),
                    ],
                ),
                (
                    "Docker".into(),
                    vec![
                        "~/Library/Containers/com.docker.docker/**".into(),
                        "~/.docker/**".into(),
                        "**/docker*".into(),
                    ],
                ),
                (
                    "Xcode".into(),
                    vec![
                        "~/Library/Developer/**".into(),
                        "/Applications/Xcode.app/**".into(),
                    ],
                ),
                (
                    "Browser".into(),
                    vec![
                        "~/Library/Application Support/Google/Chrome/**".into(),
                        "~/Library/Application Support/Arc/**".into(),
                        "**/Google Chrome*".into(),
                        "**/Safari*".into(),
                        "**/Firefox*".into(),
                    ],
                ),
                (
                    "Homebrew".into(),
                    vec!["/opt/homebrew/**".into(), "/usr/local/Cellar/**".into()],
                ),
            ]),
            each: vec![],
            derive: None,
        },
        DimensionDef {
            dimension: "Workspace".into(),
            policy: DimensionPolicy {
                question: "Which work area contains it?".into(),
                resources: vec![ResourceKind::Disk, ResourceKind::Cpu, ResourceKind::Memory],
                manual: false,
                highlight_mark: None,
            },
            marks: BTreeMap::from([
                (
                    "Repositories".into(),
                    vec!["~/repos/**".into(), "~/Projects/**".into()],
                ),
                (
                    "System & Apps".into(),
                    vec![
                        "/Applications/**".into(),
                        "/System/**".into(),
                        "/usr/**".into(),
                    ],
                ),
                (
                    "User Library".into(),
                    vec!["~/Library/**".into(), "~/.config/**".into()],
                ),
            ]),
            each: vec![],
            derive: None,
        },
        DimensionDef {
            dimension: "Project".into(),
            policy: DimensionPolicy {
                question: "Which project uses it?".into(),
                resources: vec![ResourceKind::Disk, ResourceKind::Cpu, ResourceKind::Memory],
                manual: false,
                highlight_mark: None,
            },
            marks: BTreeMap::new(),
            each: vec![
                "~/repos/*".into(),
                "~/repos/work/*".into(),
                "~/Projects/*".into(),
            ],
            derive: None,
        },
        DimensionDef {
            dimension: "Care".into(),
            policy: DimensionPolicy {
                question: "Can the owner restore or regenerate it?".into(),
                resources: vec![ResourceKind::Disk],
                manual: false,
                highlight_mark: Some("Regenerable".into()),
            },
            marks: BTreeMap::new(),
            each: vec![],
            derive: Some(DeriveRule {
                from: "Material".into(),
                map: BTreeMap::from([
                    ("Build Artifacts".into(), "Regenerable".into()),
                    ("Caches".into(), "Regenerable".into()),
                    ("Downloads".into(), "Review".into()),
                    ("Source Code".into(), "Important".into()),
                    ("Documents".into(), "Important".into()),
                    ("Media".into(), "Important".into()),
                ]),
            }),
        },
        DimensionDef {
            dimension: "Location".into(),
            policy: DimensionPolicy {
                question: "Where on the machine is it stored?".into(),
                resources: vec![ResourceKind::Disk],
                manual: false,
                highlight_mark: None,
            },
            marks: BTreeMap::from([
                ("Home".into(), vec!["~/**".into()]),
                (
                    "Root System".into(),
                    vec!["/System/**".into(), "/usr/**".into(), "/var/**".into()],
                ),
                ("Applications".into(), vec!["/Applications/**".into()]),
            ]),
            each: vec![],
            derive: None,
        },
        DimensionDef {
            dimension: "Decision".into(),
            policy: DimensionPolicy {
                question: "What did the user decide?".into(),
                resources: vec![ResourceKind::Disk],
                manual: true,
                highlight_mark: None,
            },
            marks: BTreeMap::new(),
            each: vec![],
            derive: None,
        },
    ];

    let views = vec![
        LensViewDef {
            name: "Care → Material".into(),
            description: "Separates regenerable caches/builds from important source & documents"
                .into(),
            resource: ResourceKind::Disk,
            route: LensRoute {
                arrange: vec!["Care".into(), "Material".into()],
                filters: BTreeMap::new(),
            },
        },
        LensViewDef {
            name: "Tool → Project".into(),
            description: "Group storage by toolchain (Rust, Node, Python, Docker) and project"
                .into(),
            resource: ResourceKind::Disk,
            route: LensRoute {
                arrange: vec!["Tool".into(), "Project".into()],
                filters: BTreeMap::new(),
            },
        },
        LensViewDef {
            name: "Regenerable Cleanup".into(),
            description: "Only regenerable bytes, routed by Tool and Project".into(),
            resource: ResourceKind::Disk,
            route: LensRoute {
                arrange: vec!["Tool".into(), "Project".into()],
                filters: BTreeMap::from([(
                    "Care".into(),
                    LensFilter::One(Some("Regenerable".into())),
                )]),
            },
        },
        LensViewDef {
            name: "Workloads by Tool → Project".into(),
            description: "Live CPU & Memory processes grouped by Tool and Project".into(),
            resource: ResourceKind::Cpu,
            route: LensRoute {
                arrange: vec!["Tool".into(), "Project".into()],
                filters: BTreeMap::new(),
            },
        },
    ];

    LensConfig {
        home,
        dimensions,
        views,
    }
}

pub fn default_lens_config_path() -> PathBuf {
    heft_config::directory().join("lenses").join("config.yaml")
}

pub fn load_or_create_config(path: &Path, home: &str) -> Result<LensConfig> {
    if path.exists() {
        let text = std::fs::read_to_string(path)?;
        let cfg: LensConfig = serde_yaml_ng::from_str(&text)?;
        return Ok(cfg);
    }
    let cfg = starter_config(home);
    save_config(path, &cfg)?;
    Ok(cfg)
}

pub fn save_config(path: &Path, config: &LensConfig) -> Result<()> {
    heft_config::save(path, config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_yaml_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yaml");
        let mut cfg = starter_config("/Users/example");
        let view: LensViewDef = serde_yaml_ng::from_str(
            "name: Multi
resource: disk
route:
  arrange: [Tool]
  filters: {Project: [Amber, Blue], Tool: Rust, Decision: null}",
        )
        .unwrap();
        cfg.views.push(view);
        save_config(&path, &cfg).unwrap();
        let loaded = load_or_create_config(&path, "/Users/example").unwrap();
        assert_eq!(loaded.dimensions.len(), cfg.dimensions.len());
        assert_eq!(loaded.views.len(), cfg.views.len());
        let route = &loaded.views.last().unwrap().route;
        assert_eq!(route, &cfg.views.last().unwrap().route);
        let selected = |project: &str, tool: &str| {
            route.matches(&BTreeMap::from([
                ("Project".into(), project.into()),
                ("Tool".into(), tool.into()),
            ]))
        };
        assert!(selected("Amber", "Rust"));
        assert!(selected("Blue", "Rust"));
        assert!(!selected("Green", "Rust"));
        assert!(!selected("Amber", "Node"));
    }
}

use crate::types::LensConfig;
use heft_core::Resource;

const RULES: &str = r#"
home: "~"
dimensions:
- dimension: Care
  policy:
    question: Can it be recreated, or must it be kept?
    resources: [disk]
    highlight_mark: Regenerable
  derive:
    from: Material
    map:
      Agent History: Important
      Application State: Review
      Backups: Important
      Build Artifacts: Regenerable
      Caches: Regenerable
      Configuration: Important
      Credentials: Important
      Documents: Important
      Downloads: Review
      Installed Software: Review
      Media: Important
      Model Data: Review
      Package Store: Regenerable
      Personal Data: Important
      Search Index: Regenerable
      Source Code: Important
      Trash: Review
- dimension: Material
  policy:
    question: What kind of data is this?
    resources: [disk]
  marks:
    Agent History:
    - ~/.claude/{projects,history.jsonl,file-history,transcripts}/**
    - ~/.codex/{sessions,archived_sessions,history.jsonl,memories,thread_history*}
    Application State:
    - ~/Library/**
    - ~/.local/**
    - ~/.*
    Build Artifacts:
    - ~/{repos,Projects,src}/**/{target,node_modules,.next,.nuxt,.venv,.build,.turbo}
    - ~/{repos,Projects,src}/**/{__pycache__,.pytest_cache,.mypy_cache,.ruff_cache}
    - ~/Library/Developer/Xcode/DerivedData/**
    Caches:
    - ~/Library/{Caches,Logs}/**
    - ~/{.cache,.npm,.cargo/registry,.cargo/git}/**
    - ~/Library/{Application Support,Containers,Group Containers}/**/{Cache,Caches,Code Cache,CachedData,CachedExtensionVSIXs,Crashpad}
    - ~/Library/{Application Support,Containers}/**/{GPUCache,ShaderCache,GrShaderCache,GraphiteDawnCache,DawnGraphiteCache,DawnWebGPUCache,component_crx_cache,extensions_crx_cache}
    Configuration:
    - ~/.config/**
    - ~/Library/{Preferences,LaunchAgents,SyncedPreferences}/**
    Credentials:
    - ~/{.ssh,.gnupg,Library/Keychains}/**
    Documents:
    - ~/{Documents,Desktop}/**
    Downloads:
    - ~/Downloads/**
    Installed Software:
    - ~/{Applications,.rustup,.cargo,.nvm,.bun,.local/bin,.local/opt}/**
    - ~/.local/share/{mise/installs,uv/tools,uv/python,claude/versions}/**
    - ~/Library/{Developer,Fonts,Frameworks,Java,pnpm}/**
    - ~/.codex/{packages,plugins}/**
    - ~/.claude/plugins/**
    - /{Applications,System,usr,opt,bin,sbin}/**
    Media:
    - ~/{Pictures,Movies,Music}/**
    Model Data:
    - ~/.cache/huggingface/**
    - ~/.ollama/models/**
    Package Store:
    - ~/{Library/pnpm/store,.pnpm-store,.bun/install/cache}/**
    Personal Data:
    - ~/Library/{Calendars,Mail,Messages,Reminders}/**
    - ~/Library/Group Containers/{group.com.apple.notes,group.net.whatsapp.WhatsApp.shared}/**
    Search Index:
    - ~/Library/Metadata/CoreSpotlight/**
    Source Code:
    - ~/{repos,Projects,src}/**
    Trash:
    - ~/{.Trash,.local/share/Trash}/**
- dimension: Tool
  policy:
    question: Which tool or app owns it?
  marks:
    Antigravity: [com.google.antigravity*]
    Bitwarden: [com.bitwarden.*]
    Browser: ['com.apple.Safari*', 'company.thebrowser.*', 'Google Chrome*', 'Safari*', 'Firefox*', '~/Library/Application Support/{Google/Chrome,Arc}/**']
    Bun: [~/.bun/**]
    ChatGPT: [com.openai.chat*]
    Claude: ['~/.claude/**', '~/.local/share/claude/**', 'com.anthropic.*', '**/bin/claude']
    Codex: ['~/.codex/**', 'com.openai.codex*', '**/bin/codex']
    Copilot: [~/.copilot/**]
    Cursor: ['~/.cursor/**']
    Docker: ['~/{.docker,Library/Containers/com.docker.docker}/**', '**/bin/docker*']
    Gemini: ['~/.gemini/**', 'com.google.GeminiMacOS*']
    Git: ['**/bin/git']
    Go: [~/go/**]
    Google Drive: ['com.google.drivefs*', '~/Library/Application Support/Google/DriveFS/**']
    Heft: ['~/Library/Application Support/heft/**', '~/.local/bin/heft*']
    Homebrew: [/opt/homebrew/**, /usr/local/Cellar/**]
    Hugging Face: [~/.cache/huggingface/**]
    Java: [~/Library/Java/**]
    Neovim: ['~/{.config,.local/share,.local/state}/nvim/**']
    Node:
    - ~/{.nvm,.npm}/**
    - ~/{repos,Projects,src}/**/node_modules
    - /opt/homebrew/Cellar/node*
    - '**/bin/node'
    Ollama: [~/.ollama/**]
    OpenAI: [com.openai.*]
    Python:
    - ~/{repos,Projects,src}/**/{.venv,__pycache__}
    - ~/Library/Python/**
    - /opt/homebrew/Cellar/python*
    - '**/bin/python*'
    Raycast: ['com.raycast.*', '.com.raycast.*', '~/.config/raycast/**']
    Rust:
    - ~/{.cargo,.rustup}/**
    - ~/{repos,Projects,src}/**/target
    - '**/bin/{cargo,rustc,rust-analyzer}*'
    SSH: [~/.ssh/**]
    Slack: [com.tinyspeck.*]
    Spotlight: [~/Library/Metadata/CoreSpotlight/**]
    Telegram: ['ru.keepcoder.*', '6N38VWS5BX.ru.keepcoder.*']
    VS Code: ['~/{.vscode,.vscode-shared,Library/Application Support/Code}/**', 'com.microsoft.VSCode*', Visual Studio Code.app]
    WhatsApp: ['net.whatsapp.*', 'group.net.whatsapp.*', desktop.WhatsApp]
    Xcode: [~/Library/Developer/**, /Applications/Xcode.app/**]
    iTerm: ['com.googlecode.iterm2*']
    macOS:
    - com.apple.*
    - group.com.apple.*
    - ~/Library/{Accounts,Assistant,Biome,Calendars,DuetExpertCenter,IdentityServices,IntelligencePlatform,Keychains,Mail,Messages,Metadata,Photos,Reminders,Suggestions,Trial}/**
    mise: [~/.local/share/mise/**]
    pnpm: ['~/{Library/pnpm,.pnpm-store}/**']
    tmux: [~/.tmux/**]
    uv: ['~/{.local/share,.cache}/uv/**', '**/bin/uv*']
  each:
  - /Applications/*
  - ~/Applications/*
  - /System/Applications/*
  - /System/Library/CoreServices/*
  - /System/Library/Frameworks/*
  - /System/Library/PrivateFrameworks/*
  - /usr/libexec/*
  - /usr/sbin/*
  - /usr/bin/*
  - /bin/*
  - /sbin/*
  - ~/Library/Application Support/*
  - ~/Library/Application Scripts/*
  - ~/Library/Caches/*
  - ~/Library/Containers/*
  - ~/Library/Daemon Containers/*
  - ~/Library/Group Containers/*
  - ~/Library/HTTPStorages/*
  - ~/Library/Logs/*
  - ~/Library/Preferences/*
  - ~/Library/WebKit/*
  - ~/.config/*
  - ~/.local/opt/*
  - ~/.local/share/*
  - ~/.local/state/*
- dimension: Activity
  policy:
    question: What is it used for?
  derive:
    from: Tool
    map:
      Antigravity: Development
      Arc: Browsing
      Bitwarden: Productivity
      Brave Browser: Browsing
      Browser: Browsing
      Bun: Development
      ChatGPT: AI
      Claude: AI
      Codex: AI
      Copilot: AI
      Cursor: Development
      Discord: Communication
      Docker: Infrastructure
      Gemini: AI
      Git: Development
      Go: Development
      Google Drive: Infrastructure
      Heft: Development
      Homebrew: Infrastructure
      Hugging Face: AI
      Java: Development
      Messages: Communication
      Neovim: Development
      Node: Development
      Obsidian: Productivity
      Ollama: AI
      OpenAI: AI
      Python: Development
      Raycast: System
      Rust: Development
      SSH: Infrastructure
      Slack: Communication
      Spotlight: System
      Telegram: Communication
      Terminal: Development
      VS Code: Development
      WhatsApp: Communication
      Xcode: Development
      iTerm: Development
      macOS: System
      mise: Development
      pnpm: Development
      tmux: Development
      uv: Development
      zoom.us: Communication
  marks:
    Development:
    - ~/{repos,Projects,src}/**
    Personal:
    - ~/{Desktop,Documents,Downloads,Movies,Music,Pictures}/**
    System:
    - /{System,usr,bin,sbin}/**
- dimension: Project
  policy:
    question: Which project uses it?
    from_parent: true
  each:
  - ~/repos/*
  - ~/repos/work/*
  - ~/Projects/*
- dimension: Workspace
  policy:
    question: Which part of the machine is it in?
  marks:
    Installed Apps: ['~/Applications/**', '/Applications/**']
    Personal Files: ['~/{Desktop,Documents,Downloads,Movies,Music,Pictures,Public}/**']
    Repositories: ['~/{repos,Projects,src}/**']
    System: ['/{System,Library,usr,opt,bin,sbin,var,private}/**']
    Tool Data: ['~/.*']
    User Caches: [~/.cache/**, ~/Library/Caches/**]
    User Library: [~/Library/**, ~/.config/**]
- dimension: Decision
  policy:
    question: What did the user decide?
    resources: [disk]
    manual: true
views:
- name: Care → Material
  description: What can be recreated, what needs a look and what must be kept
  resource: disk
  route: {arrange: [Care, Material]}
- name: Tool → Project
  description: Storage by owning tool, then project
  resource: disk
  route: {arrange: [Tool, Project]}
- name: Regenerable Cleanup
  description: Only data that can be recreated, by tool and project
  resource: disk
  route:
    arrange: [Tool, Project]
    filters: {Care: Regenerable}
- name: Disk · Activity → Tool
  description: Storage by what each tool is used for
  resource: disk
  route: {arrange: [Activity, Tool]}
- name: CPU · Activity → Tool
  description: Running processes by what each tool is used for
  resource: cpu
  route: {arrange: [Activity, Tool]}
- name: Memory · Activity → Tool
  description: Running processes by what each tool is used for
  resource: memory
  route: {arrange: [Activity, Tool]}
- name: Network · Activity → Tool
  description: Traffic by what each tool is used for
  resource: network
  route: {arrange: [Activity, Tool]}
"#;

pub fn starter_config(home: impl Into<String>) -> LensConfig {
    let mut config: LensConfig =
        serde_yaml_ng::from_str(RULES).expect("built-in lens rules are valid YAML");
    config.home = home.into();
    config.covers = Resource::ALL.into();
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LensEngine;

    fn mark(dimension: &str, path: &str) -> Option<String> {
        LensEngine::new(starter_config("/Users/example"))
            .unwrap()
            .classify_path(&path.replace('~', "/Users/example"))
            .remove(dimension)
    }

    #[test]
    fn only_recreatable_data_is_regenerable() {
        for path in [
            "~/repos/app/node_modules/x",
            "~/repos/app/target/debug",
            "~/Library/Caches/com.example.app",
            "~/Library/Application Support/App/Default/Code Cache/js",
            "~/Library/Metadata/CoreSpotlight/index",
            "~/Library/pnpm/store/v11",
        ] {
            assert_eq!(mark("Care", path).as_deref(), Some("Regenerable"), "{path}");
        }
        for path in [
            "~/.bun/install/global/node_modules/x",
            "~/.nvm/versions/node/v22/lib/node_modules/npm",
            "~/.codex/plugins/cache/x/node_modules/y",
            "/Applications/App.app/Contents/Resources/node_modules/z",
            "~/Library/Application Support/App/data.db",
            "~/.unknown/target/state",
        ] {
            assert_eq!(mark("Care", path).as_deref(), Some("Review"), "{path}");
        }
        for path in [
            "~/repos/app/src/main.rs",
            "~/.claude/projects/session.jsonl",
            "~/.codex/thread_history_1.sqlite",
            "~/.ssh/config",
            "~/Library/Group Containers/group.com.apple.notes/Accounts",
        ] {
            assert_eq!(mark("Care", path).as_deref(), Some("Important"), "{path}");
        }
    }

    #[test]
    fn tools_own_their_folders_rather_than_lookalike_names() {
        for (path, tool) in [
            ("~/.codex/plugins/x/node_modules/y", "Codex"),
            ("~/repos/app/node_modules/y", "Node"),
            ("/opt/homebrew/Cellar/node/26/bin/node", "Node"),
            ("/opt/homebrew/bin/tmux", "Homebrew"),
            ("/Applications/Visual Studio Code.app/Contents", "VS Code"),
            ("/Applications/Google Chrome.app/Contents", "Browser"),
            ("~/Library/Caches/com.openai.codex", "Codex"),
            ("~/Library/Containers/com.apple.Notes", "macOS"),
        ] {
            assert_eq!(mark("Tool", path).as_deref(), Some(tool), "{path}");
        }
        for path in [
            "~/repos/app/docker",
            "~/repos/app/uvicorn",
            "~/repos/app/python-notes",
        ] {
            assert_eq!(mark("Tool", path), None, "{path}");
        }
    }

    #[test]
    fn every_derived_source_and_view_exists() {
        let config = starter_config("/Users/example");
        for dimension in &config.dimensions {
            let Some(derive) = &dimension.derive else {
                continue;
            };
            let source = config.dimension(&derive.from).unwrap();
            if source.each.is_empty() {
                for mark in source.known_marks() {
                    assert!(derive.map.contains_key(mark), "{mark}");
                }
            }
        }
        for view in &config.views {
            for name in view.route.arrange.iter().chain(view.route.filters.keys()) {
                assert!(config.dimension(name).unwrap().applies_to(view.resource));
            }
        }
        assert!(config.view("care material").unwrap().resource == Resource::Disk);
    }
}

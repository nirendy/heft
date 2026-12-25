use std::path::Path;
use std::process::Command;

#[cfg(target_os = "macos")]
const OPENER: &str = "/usr/bin/open";
#[cfg(not(target_os = "macos"))]
const OPENER: &str = "xdg-open";

const PRIVACY_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

fn launch(arguments: &[&str]) -> std::io::Result<()> {
    let mut child = Command::new(OPENER).args(arguments).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn open_path(path: &str) -> std::io::Result<()> {
    launch(&[path])
}

pub fn open_privacy_settings() -> std::io::Result<()> {
    launch(&[PRIVACY_SETTINGS])
}

pub fn reveal_path(path: &str) -> std::io::Result<()> {
    if cfg!(target_os = "macos") {
        return launch(&["-R", path]);
    }
    let folder = Path::new(path).parent().and_then(Path::to_str);
    launch(&[folder.unwrap_or(path)])
}

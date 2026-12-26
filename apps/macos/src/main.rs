#[cfg(target_os = "macos")]
fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(outcome) = heft_cli::try_run_cli_from_args(&args) {
        if let Err(err) = outcome {
            std::process::exit(heft_cli::report_error(&err));
        }
        return Ok(());
    }
    heft_window::run(heft_window::Launch {
        folder: args.get(1).map(std::path::PathBuf::from),
        icon: icon(),
        menu_bar: Some(heft_menubar::attach),
    })
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!(heft_ui::tr!(needs_macos));
    std::process::exit(1);
}

#[cfg(any(target_os = "macos", test))]
fn icon() -> eframe::egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../icon/heft.png")).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_app_icon_is_a_readable_image() {
        let icon = super::icon();
        assert_eq!((icon.width, icon.height), (512, 512));
    }
}

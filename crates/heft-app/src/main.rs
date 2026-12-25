use heft_ui::tr;
mod app;
mod browse;
#[cfg(target_os = "macos")]
mod menu_bar;
mod process_rows;
mod settings;
mod state;
mod undo;
mod views;

use app::HeftApp;
use std::path::PathBuf;

fn icon() -> eframe::egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../icon/heft.png")).unwrap_or_default()
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(res) = heft_agent::try_run_cli_from_args(&args) {
        if let Err(err) = res {
            std::process::exit(heft_agent::report_error(&err));
        }
        return Ok(());
    }

    let initial_path = args.get(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        multisampling: 4,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([920.0, 620.0])
            .with_icon(icon())
            .with_title(tr!(heft_multi_lens_resource_explorer)),
        ..Default::default()
    };

    eframe::run_native(
        "Heft",
        options,
        Box::new(move |cc| Ok(Box::new(HeftApp::new(cc, initial_path)))),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_app_icon_is_a_readable_image() {
        let icon = super::icon();
        assert_eq!((icon.width, icon.height), (512, 512));
    }
}

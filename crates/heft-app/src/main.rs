mod scan;
use heft_ui::tr;
mod app;
mod settings;
mod state;
mod views;
mod worker;

use app::HeftApp;
use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(res) = heft_agent::try_run_cli_from_args(&args) {
        if let Err(err) = res {
            eprintln!(tr!(heft_fmt), err = err);
            std::process::exit(1);
        }
        return Ok(());
    }

    let initial_path = args.get(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        multisampling: 4,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([920.0, 620.0])
            .with_title(tr!(heft_multi_lens_resource_explorer)),
        ..Default::default()
    };

    eframe::run_native(
        "Heft",
        options,
        Box::new(move |cc| Ok(Box::new(HeftApp::new(cc, initial_path)))),
    )
}

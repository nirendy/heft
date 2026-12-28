mod activity_bar;
mod app;
mod browse;
mod process_labels;
mod process_rows;
mod settings;
mod state;
mod time_bar;
mod undo;
mod views;

use app::HeftApp;
use heft_application::monitor::Monitor;
use heft_ui::meters::{MenuBar, MenuBarInput};
use heft_ui::tr;
use std::path::PathBuf;

pub type AttachMenuBar = fn(&egui::Context, &Monitor, MenuBarInput<'_>) -> Box<dyn MenuBar>;

#[derive(Default)]
pub struct Launch {
    pub folder: Option<PathBuf>,
    pub icon: eframe::egui::IconData,
    pub menu_bar: Option<AttachMenuBar>,
}

pub fn run(launch: Launch) -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        multisampling: 4,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([920.0, 620.0])
            .with_icon(launch.icon)
            .with_title(tr!(heft_multi_lens_resource_explorer)),
        ..Default::default()
    };
    let (folder, menu_bar) = (launch.folder, launch.menu_bar);
    eframe::run_native(
        "Heft",
        options,
        Box::new(move |cc| Ok(Box::new(HeftApp::new(cc, folder, menu_bar)))),
    )
}

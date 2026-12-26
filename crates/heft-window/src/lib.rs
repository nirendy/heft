mod app;
mod browse;
#[cfg(feature = "agent-review")]
mod follow;
mod process_rows;
mod settings;
mod state;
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

pub fn run_from_args(mut launch: Launch) -> eframe::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some(std::ffi::OsStr::new("--follow-agent")) {
        #[cfg(feature = "agent-review")]
        return follow::run(launch, args.next().is_some());
        #[cfg(not(feature = "agent-review"))]
        {
            eprintln!("{}", tr!(agent_unavailable));
            std::process::exit(2);
        }
    }
    launch.folder = first.map(PathBuf::from);
    run(launch)
}

fn options(icon: egui::IconData) -> eframe::NativeOptions {
    eframe::NativeOptions {
        multisampling: 4,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([920.0, 620.0])
            .with_icon(icon)
            .with_title(tr!(heft_multi_lens_resource_explorer)),
        ..Default::default()
    }
}

pub fn run(launch: Launch) -> eframe::Result<()> {
    let options = options(launch.icon);
    let (folder, menu_bar) = (launch.folder, launch.menu_bar);
    eframe::run_native(
        "Heft",
        options,
        Box::new(move |cc| Ok(Box::new(HeftApp::new(&cc.egui_ctx, folder, menu_bar)))),
    )
}

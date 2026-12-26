use heft_ui::tr;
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

    let follow = args.get(1).is_some_and(|arg| arg == "--follow-agent");
    if follow && args.len() != 2 {
        eprintln!("{}", tr!(agent_usage));
        std::process::exit(2);
    }
    if follow {
        #[cfg(not(feature = "agent-review"))]
        {
            eprintln!("{}", tr!(agent_unavailable));
            std::process::exit(2);
        }
        #[cfg(feature = "agent-review")]
        if !heft_agent::agent_review_enabled() {
            eprintln!("{}", tr!(agent_disabled));
            std::process::exit(2);
        }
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
        Box::new(move |cc| {
            #[cfg(feature = "agent-review")]
            if follow {
                return Ok(Box::new(follow::Follow::new(&cc.egui_ctx)));
            }
            Ok(Box::new(HeftApp::new(&cc.egui_ctx, initial_path)))
        }),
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

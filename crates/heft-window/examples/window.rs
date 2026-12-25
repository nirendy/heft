fn main() -> eframe::Result<()> {
    heft_window::run(heft_window::Launch {
        folder: std::env::args_os().nth(1).map(Into::into),
        ..Default::default()
    })
}

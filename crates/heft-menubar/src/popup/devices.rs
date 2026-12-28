use super::parts::percent_history;
use crate::feed::MachineReadings;
use egui::Ui;
use heft_core::Resource;
use heft_core::resources::TelemetrySnapshot;
use heft_ui::Theme;
use heft_ui::readings::{battery_facts, gpu_facts, resource_color, show_facts};

pub(super) fn gpu_details(
    ui: &mut Ui,
    readings: &MachineReadings,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) {
    if sample.hardware.gpu_pct.is_some() {
        let color = resource_color(Resource::Memory, theme);
        percent_history(ui, readings, 60.0, |point| point.gpu_pct, color, theme);
    }
    show_facts(ui, &gpu_facts(sample), theme);
}

pub(super) fn battery_details(
    ui: &mut Ui,
    _: &MachineReadings,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) {
    show_facts(ui, &battery_facts(sample), theme);
}

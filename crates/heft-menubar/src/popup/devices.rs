use super::parts::{facts, overview, percent_history};
use crate::feed::MachineReadings;
use egui::{Color32, Label, RichText, Ui};
use heft_core::Resource;
use heft_core::resources::TelemetrySnapshot;
use heft_ui::meters::Panel;
use heft_ui::readings::{battery_facts, busiest_gpu, gpu_facts, low_battery, resource_color};
use heft_ui::{Segment, Theme};

fn level(ui: &mut Ui, panel: Panel, pct: f32, color: Color32, theme: &Theme) {
    let share = pct / 100.0;
    overview(
        ui,
        panel.label(),
        pct,
        &[Segment { share, color }],
        &[],
        theme,
    );
}

pub(super) fn gpu_details(
    ui: &mut Ui,
    readings: &MachineReadings,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) {
    let color = resource_color(Resource::Memory, theme);
    if let Some(used) = sample.hardware.gpu_pct {
        level(ui, Panel::Gpu, used, color, theme);
        if let Some(busiest) = busiest_gpu(&sample.hardware.gpus) {
            let busiest = RichText::new(busiest).size(12.0).color(theme.text_dim);
            ui.vertical_centered(|ui| ui.add(Label::new(busiest).truncate()));
        }
    }
    facts(ui, &gpu_facts(sample), theme);
    if sample.hardware.gpu_pct.is_some() {
        percent_history(ui, readings, 60.0, |point| point.gpu_pct, color, theme);
    }
}

pub(super) fn battery_details(
    ui: &mut Ui,
    sample: &TelemetrySnapshot,
    alert_pct: u8,
    theme: &Theme,
) {
    if let Some(charge) = sample.hardware.battery_pct {
        let is_low = low_battery(&sample.hardware, alert_pct);
        let color = if is_low { theme.warn } else { theme.ok };
        level(ui, Panel::Battery, f32::from(charge), color, theme);
    }
    facts(ui, &battery_facts(sample, alert_pct), theme);
}

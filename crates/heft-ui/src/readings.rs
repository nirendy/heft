use crate::theme::Theme;
use crate::{IconKind, Segment, cr, tr};
use egui::{Align, Color32, FontId, Label, Layout, RichText, Sense, Ui, Vec2};
use heft_core::Resource;
use heft_core::format::{format_bytes, format_pct};
use heft_core::resources::{Gpu, GpuState, HardwareSnapshot, MemoryPressure, TelemetrySnapshot};

pub const DISK_FULL_PCT: f32 = 95.0;
const DISK_LOW_PCT: f32 = 85.0;
const LEAST_BATTERY_WATTS: f32 = 0.05;
const WIDEST_LABEL_SHARE: f32 = 0.4;

pub struct Part<Amount> {
    pub label: &'static str,
    pub amount: Amount,
    pub share: f32,
    pub color: Color32,
}

pub fn segments<Amount>(parts: &[Part<Amount>]) -> Vec<Segment> {
    let segment = |part: &Part<Amount>| Segment {
        share: part.share,
        color: part.color,
    };
    parts.iter().map(segment).collect()
}

pub fn resource_icon(resource: Resource) -> IconKind {
    match resource {
        Resource::Disk => IconKind::Disk,
        Resource::Cpu => IconKind::Cpu,
        Resource::Memory => IconKind::Memory,
        Resource::Network => IconKind::Network,
    }
}

pub fn disk_alert(used_pct: f32, theme: &Theme) -> Option<Color32> {
    if used_pct >= DISK_FULL_PCT {
        Some(theme.danger)
    } else {
        (used_pct >= DISK_LOW_PCT).then_some(theme.warn)
    }
}

pub fn resource_color(resource: Resource, theme: &Theme) -> Color32 {
    match resource {
        Resource::Disk | Resource::Cpu => theme.accent,
        Resource::Memory => theme.accent2,
        Resource::Network => theme.ok,
    }
}

pub fn cpu_parts(sample: &TelemetrySnapshot, theme: &Theme) -> Vec<Part<f32>> {
    let part = |label, amount: f32, color| Part {
        label,
        amount,
        share: amount / 100.0,
        color,
    };
    match sample.details.user_pct.zip(sample.details.system_pct) {
        Some((user, system)) => vec![
            part(tr!(popup_user), user, theme.accent),
            part(tr!(popup_system), system, theme.accent2),
        ],
        None => vec![part(tr!(popup_used), sample.cpu.total_pct, theme.accent)],
    }
}

pub fn memory_parts(sample: &TelemetrySnapshot, theme: &Theme) -> Vec<Part<u64>> {
    let used = sample.memory.used_bytes;
    let total = sample.memory.total_bytes.max(1) as f64;
    let part = |label, amount: u64, color| Part {
        label,
        amount,
        share: (amount as f64 / total) as f32,
        color,
    };
    let details = &sample.details;
    let Some((wired, compressed)) = details.wired_bytes.zip(details.compressed_bytes) else {
        return vec![part(tr!(popup_used), used, theme.accent2)];
    };
    let app = used.saturating_sub(wired).saturating_sub(compressed);
    vec![
        part(tr!(popup_app_memory), app, theme.accent2),
        part(tr!(popup_wired), wired, theme.accent),
        part(tr!(popup_compressed), compressed, theme.warn),
    ]
}

pub fn pressure_text(sample: &TelemetrySnapshot) -> Option<String> {
    let level = match sample.memory.pressure? {
        MemoryPressure::Normal => tr!(popup_pressure_normal),
        MemoryPressure::Warning => tr!(popup_pressure_warning),
        MemoryPressure::Critical => tr!(popup_pressure_critical),
    };
    let free = sample.details.memory_free_pct.filter(|free| *free <= 100);
    Some(match free {
        Some(free) => format!(tr!(popup_pressure_fmt), level = level, pct = 100 - free),
        None => level.to_owned(),
    })
}

pub fn uptime_text(seconds: u64) -> String {
    let minutes = seconds / 60;
    let (days, hours) = (minutes / 1440, minutes / 60 % 24);
    if days > 0 {
        format!(tr!(popup_days_fmt), days, hours)
    } else if hours > 0 {
        format!(tr!(popup_hours_fmt), hours, minutes % 60)
    } else {
        format!(tr!(popup_minutes_fmt), minutes)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub label: String,
    pub value: String,
    swatch: Option<Color32>,
    pub alert: bool,
    pub hint: Option<&'static str>,
}

impl Fact {
    pub fn new(label: impl Into<String>, value: String) -> Self {
        Self {
            label: label.into(),
            value,
            swatch: None,
            alert: false,
            hint: None,
        }
    }

    pub fn colored(self, color: Color32) -> Self {
        Self {
            swatch: Some(color),
            ..self
        }
    }

    pub fn alert_if(self, alert: bool) -> Self {
        Self { alert, ..self }
    }

    pub fn explained(self, hint: &'static str) -> Self {
        Self {
            hint: Some(hint),
            ..self
        }
    }

    fn show(&self, ui: &mut Ui, theme: &Theme) {
        let shown = ui.horizontal(|ui| {
            ui.set_min_height(17.0);
            ui.spacing_mut().item_spacing.x = 6.0;
            if let Some(color) = self.swatch {
                let (mark, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                ui.painter().rect_filled(mark, cr(2.5), color);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let color = if self.alert { theme.warn } else { theme.text };
                let value = RichText::new(&self.value).size(11.5).color(color);
                let label = ui.painter().layout_no_wrap(
                    self.label.clone(),
                    FontId::proportional(11.5),
                    color,
                );
                let row = ui.available_width();
                let label_width = label.rect.width().min(row * WIDEST_LABEL_SHARE);
                ui.scope(|ui| {
                    ui.set_max_width(row - label_width - ui.spacing().item_spacing.x);
                    ui.add(Label::new(value).truncate());
                });
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let label = RichText::new(&self.label).size(11.5);
                    ui.add(Label::new(label.color(theme.text_dim)).truncate());
                });
            });
        });
        if let Some(hint) = self.hint {
            shown.response.on_hover_text(hint);
        }
    }
}

pub fn show_facts(ui: &mut Ui, facts: &[Fact], theme: &Theme) {
    ui.spacing_mut().item_spacing.y = 2.0;
    for fact in facts {
        fact.show(ui, theme);
    }
}

pub fn celsius(degrees: f32) -> String {
    format!(tr!(popup_temperature_fmt), degrees)
}

pub fn gpu_facts(sample: &TelemetrySnapshot) -> Vec<Fact> {
    match sample.hardware.gpus.as_slice() {
        [gpu] => only_gpu(gpu),
        gpus => gpus
            .iter()
            .enumerate()
            .map(|(index, gpu)| {
                Fact::new(gpu_label(gpus, index), gpu_summary(gpu))
                    .alert_if(gpu.state == GpuState::NotResponding)
            })
            .collect(),
    }
}

fn gpu_label(gpus: &[Gpu], index: usize) -> String {
    let name = gpu_name(&gpus[index]);
    let same = |other: &&Gpu| gpu_name(other) == name;
    if gpus.iter().filter(same).count() > 1 {
        let earlier = gpus[..index].iter().filter(same).count();
        format!("{} {}", name, earlier + 1)
    } else {
        name.to_owned()
    }
}

pub fn busiest_gpu(gpus: &[Gpu]) -> Option<String> {
    let used = gpus.iter().enumerate();
    let used = used.filter_map(|(index, gpu)| Some((index, gpu.usage_pct?)));
    let busiest = used
        .filter(|(_, pct)| *pct > 0.0)
        .max_by(|a, b| a.1.total_cmp(&b.1));
    let text = match busiest {
        Some((index, _)) => format!(tr!(gpu_busiest_name_fmt), gpu_label(gpus, index)),
        None => format!(tr!(gpu_busiest_of_fmt), gpus.len()),
    };
    (gpus.len() > 1).then_some(text)
}

pub fn gpu_headline(hardware: &HardwareSnapshot) -> String {
    match hardware.gpu_pct {
        Some(pct) if hardware.gpus.len() > 1 => format!(tr!(gpu_busiest_fmt), format_pct(pct)),
        Some(pct) => format_pct(pct),
        None => tr!(meter_waiting).to_owned(),
    }
}

fn gpu_name(gpu: &Gpu) -> &str {
    if gpu.name.is_empty() {
        tr!(activity_gpu)
    } else {
        &gpu.name
    }
}

fn gpu_state(gpu: &Gpu) -> Option<&'static str> {
    match gpu.state {
        GpuState::Asleep => Some(tr!(gpu_asleep)),
        GpuState::NotResponding => Some(tr!(gpu_not_responding)),
        GpuState::Awake if gpu.usage_pct.is_none() => Some(tr!(gpu_usage_unknown)),
        GpuState::Awake => None,
    }
}

fn gpu_summary(gpu: &Gpu) -> String {
    let usage = gpu.usage_pct.map(format_pct).unwrap_or_default();
    let first = gpu_state(gpu).map_or(usage, str::to_owned);
    let rest = [gpu.memory_used.map(format_bytes), gpu.celsius.map(celsius)];
    let parts: Vec<String> = [first]
        .into_iter()
        .chain(rest.into_iter().flatten())
        .collect();
    parts.join(" · ")
}

fn only_gpu(gpu: &Gpu) -> Vec<Fact> {
    let model = (!gpu.name.is_empty()).then(|| Fact::new(tr!(gpu_model), gpu.name.clone()));
    let state = gpu_state(gpu).map(|state| {
        Fact::new(tr!(gpu_usage), state.to_owned())
            .alert_if(gpu.state == GpuState::NotResponding)
            .explained(match gpu.state {
                GpuState::Awake => tr!(gpu_usage_unknown_hint),
                GpuState::Asleep => tr!(gpu_asleep_hint),
                GpuState::NotResponding => tr!(gpu_not_responding_hint),
            })
    });
    let memory = gpu.memory_used.map(|used| {
        let value = match gpu.memory_total {
            Some(total) => format!(tr!(gpu_memory_fmt), format_bytes(used), format_bytes(total)),
            None => format_bytes(used),
        };
        Fact::new(tr!(activity_gpu_memory), value)
    });
    let warmth = gpu
        .celsius
        .map(|degrees| Fact::new(tr!(gpu_temperature), celsius(degrees)));
    [model, state, memory, warmth]
        .into_iter()
        .flatten()
        .collect()
}

pub fn low_battery(hardware: &HardwareSnapshot, alert_pct: u8) -> bool {
    hardware.charging != Some(true) && hardware.battery_pct.is_some_and(|pct| pct <= alert_pct)
}

pub fn power_state(hardware: &HardwareSnapshot, alert_pct: u8) -> Option<&'static str> {
    let is_low = low_battery(hardware, alert_pct);
    match (hardware.charging, hardware.plugged_in) {
        (Some(true), _) => Some(tr!(activity_charging)),
        (Some(false), Some(true)) if is_low => Some(tr!(activity_plugged_in_not_charging)),
        (_, Some(true)) => Some(tr!(activity_plugged_in)),
        (_, Some(false)) => Some(tr!(activity_on_battery)),
        _ => None,
    }
}

pub fn battery_facts(sample: &TelemetrySnapshot, alert_pct: u8) -> Vec<Fact> {
    let hardware = &sample.hardware;
    let is_low = low_battery(hardware, alert_pct);
    let state = power_state(hardware, alert_pct);
    let watts = hardware
        .battery_watts
        .filter(|watts| *watts >= LEAST_BATTERY_WATTS);
    let whole = |pct: u8| format!(tr!(activity_whole_pct_fmt), pct);
    [
        state.map(|state| Fact::new(tr!(reading_power), state.to_owned()).alert_if(is_low)),
        watts.map(|watts| {
            let value = format!(tr!(activity_watts_fmt), watts);
            Fact::new(tr!(activity_battery_power), value)
        }),
        hardware
            .battery_health_pct
            .map(|pct| Fact::new(tr!(activity_battery_health), whole(pct))),
        hardware
            .cycles
            .map(|cycles| Fact::new(tr!(activity_battery_cycles), cycles.to_string())),
        sample
            .details
            .battery_celsius
            .map(|degrees| Fact::new(tr!(reading_battery_warmth), celsius(degrees))),
    ]
    .into_iter()
    .flatten()
    .chain(
        hardware.bluetooth.iter().map(|(name, level)| {
            Fact::new(name.as_str(), whole(*level)).alert_if(*level <= alert_pct)
        }),
    )
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uptime_names_its_two_largest_units() {
        for (seconds, text) in [
            (59, "0m"),
            (3_700, "1h 1m"),
            (86_399, "23h 59m"),
            (273_600, "3d 4h"),
        ] {
            assert_eq!(uptime_text(seconds), text);
        }
    }

    #[test]
    fn used_memory_is_divided_only_when_every_part_is_known() {
        let theme = crate::theme_for(crate::ThemeKind::Obsidian);
        let mut sample = TelemetrySnapshot::default();
        sample.memory.used_bytes = 100;
        sample.details.wired_bytes = Some(30);
        let bytes = |sample: &TelemetrySnapshot| -> Vec<u64> {
            let parts = memory_parts(sample, &theme);
            parts.iter().map(|part| part.amount).collect()
        };
        assert_eq!(bytes(&sample), [100]);
        sample.details.compressed_bytes = Some(50);
        assert_eq!(bytes(&sample), [20, 30, 50]);
    }

    #[test]
    fn plugging_in_an_empty_battery_does_not_clear_the_warning() {
        let mut sample = TelemetrySnapshot::default();
        sample.hardware.plugged_in = Some(true);
        sample.hardware.charging = Some(false);
        sample.hardware.battery_pct = Some(0);
        assert!(battery_facts(&sample, 20)[0].alert);
        sample.hardware.charging = Some(true);
        assert!(!battery_facts(&sample, 20)[0].alert);
    }

    #[test]
    fn a_resting_battery_shows_no_power() {
        let mut sample = TelemetrySnapshot::default();
        sample.hardware.battery_watts = Some(0.0);
        assert!(battery_facts(&sample, 20).is_empty());
    }
}

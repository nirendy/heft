mod module;
mod pages;
mod parts;
mod timeline;

pub(super) use module::{Module, navigate_modules};
pub(super) use pages::render_module;

use egui::{Align, Color32, Label, Layout, ProgressBar, RichText, Ui};
use heft_core::Resource;
use heft_core::format::{format_bytes, format_pct};
use heft_core::resources::{InterfaceActivity, TelemetryHistory, TelemetrySnapshot};
use heft_ui::{Sparkline, Theme, paint_sparkline_area, tr};

const NARROWEST_COLUMN: f32 = 230.0;
const MOST_COLUMNS: usize = 4;
const SHOWN_INTERFACES: usize = 4;
const TREND_HEIGHT: f32 = 44.0;
const LOW_BATTERY_PCT: u8 = 20;
const HOT_CHIP_CELSIUS: f32 = 95.0;

#[derive(Debug, Clone, PartialEq)]
struct Fact {
    label: String,
    value: String,
    share: Option<f32>,
    alert: bool,
}

impl Fact {
    fn new(label: impl Into<String>, value: String) -> Self {
        Self {
            label: label.into(),
            value,
            share: None,
            alert: false,
        }
    }

    fn filled(self, share: f32) -> Self {
        Self {
            share: Some(share.clamp(0.0, 1.0)),
            ..self
        }
    }

    fn alert_if(self, alert: bool) -> Self {
        Self { alert, ..self }
    }
}

struct Trend {
    values: Vec<f32>,
    max_val: f32,
    now: String,
    color: Color32,
}

struct Panel {
    title: &'static str,
    trend: Option<Trend>,
    facts: Vec<Fact>,
    folded: Vec<Fact>,
}

impl Panel {
    fn of_facts(title: &'static str, facts: Vec<Fact>) -> Option<Self> {
        (!facts.is_empty()).then_some(Self {
            title,
            trend: None,
            facts,
            folded: Vec::new(),
        })
    }
}

fn rate(bytes_per_sec: u64) -> String {
    Resource::Network.unit().format(bytes_per_sec)
}

fn celsius(degrees: f32) -> String {
    format!(tr!(popup_temperature_fmt), degrees)
}

fn uptime(seconds: u64) -> String {
    let hours = seconds / 3600;
    if hours >= 24 {
        format!(tr!(popup_days_fmt), hours / 24, hours % 24)
    } else {
        format!(tr!(popup_hours_fmt), hours, seconds / 60 % 60)
    }
}

fn gpu(history: &TelemetryHistory, sample: &TelemetrySnapshot, theme: &Theme) -> Option<Panel> {
    let hardware = &sample.hardware;
    let trend = hardware.gpu_pct.map(|now| Trend {
        values: history.iter().filter_map(|s| s.hardware.gpu_pct).collect(),
        max_val: 100.0,
        now: format_pct(now),
        color: theme.accent2,
    });
    let memory = hardware
        .gpu_memory_bytes
        .map(|bytes| Fact::new(tr!(activity_gpu_memory), format_bytes(bytes)));
    (trend.is_some() || memory.is_some()).then(|| Panel {
        title: tr!(activity_gpu),
        trend,
        facts: memory.into_iter().collect(),
        folded: Vec::new(),
    })
}

fn disk(history: &TelemetryHistory, sample: &TelemetrySnapshot, theme: &Theme) -> Option<Panel> {
    let total = |s: &TelemetrySnapshot| {
        let disk = s.details.disk?;
        Some(disk.read_per_sec.saturating_add(disk.written_per_sec))
    };
    let activity = sample.details.disk?;
    let values: Vec<f32> = history
        .iter()
        .filter_map(|s| total(s).map(|bytes| bytes as f32))
        .collect();
    let max_val = values.iter().copied().fold(10_000.0, f32::max);
    Some(Panel {
        title: tr!(activity_disk),
        trend: Some(Trend {
            values,
            max_val,
            now: rate(total(sample)?),
            color: theme.accent,
        }),
        facts: vec![
            Fact::new(tr!(popup_read), rate(activity.read_per_sec)),
            Fact::new(tr!(popup_write), rate(activity.written_per_sec)),
        ],
        folded: Vec::new(),
    })
}

fn battery_state(sample: &TelemetrySnapshot) -> Option<&'static str> {
    let hardware = &sample.hardware;
    match (hardware.charging, hardware.plugged_in) {
        (Some(true), _) => Some(tr!(activity_charging)),
        (_, Some(true)) => Some(tr!(activity_plugged_in)),
        (_, Some(false)) => Some(tr!(activity_on_battery)),
        _ => None,
    }
}

fn power(sample: &TelemetrySnapshot) -> Option<Panel> {
    let hardware = &sample.hardware;
    let charge = hardware.battery_pct.map(|pct| {
        let level = format!(tr!(activity_whole_pct_fmt), pct);
        let value = match battery_state(sample) {
            Some(state) => format!(tr!(activity_pair_fmt), level, state),
            None => level,
        };
        let supplied = hardware.charging == Some(true) || hardware.plugged_in == Some(true);
        Fact::new(tr!(activity_battery), value)
            .filled(f32::from(pct) / 100.0)
            .alert_if(pct <= LOW_BATTERY_PCT && !supplied)
    });
    let watts = hardware
        .battery_watts
        .map(|watts| format!(tr!(activity_watts_fmt), watts));
    let volts = hardware
        .battery_volts
        .map(|volts| format!(tr!(activity_volts_fmt), volts));
    let flow = match (watts, volts) {
        (Some(watts), Some(volts)) => Some(format!(tr!(activity_pair_fmt), watts, volts)),
        (watts, volts) => watts.or(volts),
    };
    let health = hardware
        .battery_health_pct
        .map(|pct| format!(tr!(activity_whole_pct_fmt), pct));
    let facts = [
        charge,
        flow.map(|value| {
            Fact::new(
                if hardware.battery_watts.is_some() {
                    tr!(activity_battery_power)
                } else {
                    tr!(activity_voltage)
                },
                value,
            )
        }),
        health.map(|value| Fact::new(tr!(activity_battery_health), value)),
        hardware
            .cycles
            .map(|cycles| Fact::new(tr!(activity_battery_cycles), cycles.to_string())),
    ];
    Panel::of_facts(tr!(activity_power), facts.into_iter().flatten().collect())
}

fn sensors(sample: &TelemetrySnapshot) -> Option<Panel> {
    let details = &sample.details;
    let chip = details.chip_celsius.map(|degrees| {
        Fact::new(tr!(popup_chip), celsius(degrees)).alert_if(degrees >= HOT_CHIP_CELSIUS)
    });
    let storage = details
        .storage_celsius
        .map(|degrees| Fact::new(tr!(popup_storage), celsius(degrees)));
    let fan = sample
        .hardware
        .fan_rpm
        .map(|rpm| Fact::new(tr!(activity_fan), format!(tr!(activity_rpm_fmt), rpm)));
    let facts = [chip, storage, fan].into_iter().flatten().collect();
    Panel::of_facts(tr!(activity_sensors), facts)
}

fn system(sample: &TelemetrySnapshot) -> Option<Panel> {
    let (hardware, memory) = (&sample.hardware, &sample.memory);
    let count = |label, amount: Option<usize>| amount.map(|n| Fact::new(label, n.to_string()));
    let load = sample.cpu.load_avg;
    let load = load.iter().any(|load| *load > 0.0).then(|| {
        let value = format!(tr!(activity_load_fmt), load[0], load[1], load[2]);
        Fact::new(tr!(popup_load), value)
    });
    let swap = (memory.swap_total > 0).then(|| {
        let used = format_bytes(memory.swap_used);
        let value = format!(tr!(popup_of_fmt), used, format_bytes(memory.swap_total));
        let share = memory.swap_used as f64 / memory.swap_total as f64;
        Fact::new(tr!(popup_swap), value).filled(share as f32)
    });
    let facts = [
        count(tr!(processes), hardware.processes),
        count(tr!(activity_running), hardware.running),
        load,
        swap,
        sample
            .details
            .uptime_secs
            .map(|seconds| Fact::new(tr!(popup_uptime), uptime(seconds))),
    ];
    Panel::of_facts(tr!(activity_system), facts.into_iter().flatten().collect())
}

fn interface_facts(interface: &InterfaceActivity) -> impl Iterator<Item = Fact> {
    let received = rate(interface.received_per_sec);
    let sent = rate(interface.sent_per_sec);
    let traffic = format!(tr!(network_down_up_fmt), down = received, up = sent);
    let faults = (interface.errors > 0 || interface.dropped.is_some_and(|v| v > 0)).then(|| {
        let label = format!(tr!(activity_faults_fmt), interface.name);
        let value = match interface.dropped {
            Some(dropped) => format!(tr!(activity_fault_counts_fmt), interface.errors, dropped),
            None => format!(tr!(activity_errors_fmt), interface.errors),
        };
        Fact::new(label, value).alert_if(true)
    });
    std::iter::once(Fact::new(interface.name.as_str(), traffic)).chain(faults)
}

fn interfaces(sample: &TelemetrySnapshot) -> Option<Panel> {
    let mut busiest: Vec<&InterfaceActivity> = sample.hardware.interfaces.iter().collect();
    busiest.sort_by_key(|interface| {
        let traffic = interface
            .received_per_sec
            .saturating_add(interface.sent_per_sec);
        std::cmp::Reverse(traffic)
    });
    let shown_count = busiest.len().min(SHOWN_INTERFACES);
    let (shown, folded) = busiest.split_at_mut(shown_count);
    let by_name = |group: &mut [&InterfaceActivity]| -> Vec<Fact> {
        group.sort_by(|a, b| a.name.cmp(&b.name));
        group.iter().flat_map(|one| interface_facts(one)).collect()
    };
    let panel = Panel::of_facts(tr!(activity_interfaces), by_name(shown))?;
    Some(Panel {
        folded: by_name(folded),
        ..panel
    })
}

fn panels(history: &TelemetryHistory, sample: &TelemetrySnapshot, theme: &Theme) -> Vec<Panel> {
    [
        gpu(history, sample, theme),
        disk(history, sample, theme),
        interfaces(sample),
        system(sample),
        power(sample),
        sensors(sample),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn columns_within(width: f32, panels: usize) -> usize {
    ((width / NARROWEST_COLUMN) as usize).clamp(1, panels.clamp(1, MOST_COLUMNS))
}

pub(super) fn render_host_activity(
    ui: &mut Ui,
    history: &TelemetryHistory,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) {
    let panels = panels(history, sample, theme);
    if panels.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.separator();
    let visible = ui.clip_rect().right() - ui.cursor().left() - 12.0;
    let width = ui.available_width().min(visible).max(120.0);
    ui.push_id(("host_activity", &sample.host.id), |ui| {
        ui.set_max_width(width);
        ui.columns(columns_within(width, panels.len()), |columns| {
            for panel in &panels {
                let shortest = columns
                    .iter_mut()
                    .min_by(|a, b| a.cursor().top().total_cmp(&b.cursor().top()));
                if let Some(ui) = shortest {
                    render_panel(ui, panel, theme);
                }
            }
        });
    });
}

fn render_panel(ui: &mut Ui, panel: &Panel, theme: &Theme) {
    ui.spacing_mut().item_spacing.y = 3.0;
    match &panel.trend {
        Some(trend) => {
            let chart = Sparkline {
                values: &trend.values,
                max_val: trend.max_val,
                line_color: trend.color,
                title: panel.title,
                current_label: &trend.now,
                scrubbed_idx: None,
                height: TREND_HEIGHT,
            };
            paint_sparkline_area(ui, chart, theme);
        }
        None => {
            let title = RichText::new(panel.title).size(12.5).strong();
            ui.label(title.color(theme.text));
        }
    }
    for fact in &panel.facts {
        render_fact(ui, fact, theme);
    }
    if !panel.folded.is_empty() {
        let title = RichText::new(tr!(activity_more_interfaces)).size(11.5);
        egui::CollapsingHeader::new(title.color(theme.text_dim))
            .id_salt(panel.title)
            .show(ui, |ui| {
                for fact in &panel.folded {
                    render_fact(ui, fact, theme);
                }
            });
    }
    ui.add_space(10.0);
}

fn render_fact(ui: &mut Ui, fact: &Fact, theme: &Theme) {
    let color = if fact.alert { theme.warn } else { theme.text };
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let value = RichText::new(&fact.value).size(11.5).color(color);
            ui.add(Label::new(value).truncate());
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let label = RichText::new(&fact.label).size(11.5);
                ui.add(Label::new(label.color(theme.text_dim)).truncate());
            });
        });
    });
    if let Some(share) = fact.share {
        let fill = if fact.alert { theme.warn } else { theme.ok };
        ui.add(ProgressBar::new(share).desired_height(4.0).fill(fill));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn voltage_without_current_is_not_power() {
        let mut sample = TelemetrySnapshot::default();
        sample.hardware.battery_volts = Some(12.0);
        assert_ne!(
            power(&sample).unwrap().facts[0].label,
            tr!(activity_battery_power)
        );
    }
}

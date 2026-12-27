use super::parts::{
    Part, Summary, TopProcesses, fact_section, fact_sections, meter, no_readings, pair_columns,
    section,
};
use super::timeline::{Scale, Timeline};
use super::{Fact, Module, battery_state, celsius, interfaces, power, rate, sensors, uptime};
use crate::state::{HostRuntimeState, ResourceTab};
use crate::views::overview::{OverviewAction, connection_badge};
use egui::{Align, Layout, RichText, ScrollArea, Ui};
use heft_core::format::{format_bytes, format_pct};
use heft_core::resources::{MemoryPressure, TelemetryHistory, TelemetrySnapshot};
use heft_core::{AmountUnit, HostId, Resource};
use heft_ui::{PillStyle, Theme, pill_button, tr};
use std::collections::HashMap;

pub(in crate::views) fn render_module(
    ui: &mut Ui,
    module: Module,
    host: &HostRuntimeState,
    hosts: &HashMap<HostId, HostRuntimeState>,
    theme: &Theme,
) -> Option<OverviewAction> {
    let mut action = None;
    ScrollArea::vertical()
        .id_salt(("host_activity_module", module, &host.profile.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if module == Module::Remote {
                action = remote(ui, hosts, theme);
                return;
            }
            let history = &host.telemetry_history;
            let Some(sample) = history.latest() else {
                no_readings(ui, tr!(sampling_live_cpu_memory_telemetry), theme);
                return;
            };
            match module {
                Module::Dashboard | Module::Remote => {}
                Module::Cpu => cpu(ui, history, sample, theme),
                Module::Gpu => gpu(ui, history, sample, theme),
                Module::Memory => memory(ui, history, sample, theme),
                Module::Disk => disk(ui, history, sample, theme),
                Module::Sensors => sensor_page(ui, history, sample, theme),
                Module::Network => network(ui, history, sample, theme),
                Module::Battery => battery(ui, history, sample, theme),
                Module::Bluetooth => bluetooth(ui, sample, theme),
                Module::Clock => clock(ui, sample, theme),
            }
        });
    action
}

fn whole_pct(pct: f32) -> String {
    format!(tr!(module_pct_fmt), pct)
}

fn cpu(ui: &mut Ui, history: &TelemetryHistory, sample: &TelemetrySnapshot, theme: &Theme) {
    let (cpu, details, hardware) = (&sample.cpu, &sample.details, &sample.hardware);
    let part = |label, pct: f32, color| Part {
        label,
        value: whole_pct(pct),
        share: pct / 100.0,
        color,
    };
    let parts = match details.system_pct.zip(details.user_pct) {
        Some((system, user)) => vec![
            part(tr!(popup_system), system, theme.danger),
            part(tr!(popup_user), user, theme.accent),
        ],
        None => vec![part(tr!(popup_used), cpu.total_pct, theme.accent)],
    };
    let cores = &cpu.per_core_pct;
    let efficiency = details
        .efficiency_cores
        .filter(|count| (1..cores.len()).contains(count));
    let title = match sample.host.cpu_brand.trim() {
        "" => tr!(cpu),
        brand => brand,
    };
    Summary {
        title: title.to_owned(),
        note: match efficiency {
            Some(count) => format!(tr!(module_core_split_fmt), count, cores.len() - count),
            None => format!(tr!(module_cores_fmt), sample.host.core_count),
        },
        used_pct: cpu.total_pct,
        parts,
        rest: (tr!(popup_idle), whole_pct((100.0 - cpu.total_pct).max(0.0))),
    }
    .show(ui, theme);

    Timeline {
        title: tr!(module_usage_history),
        live: |sample| Some(sample.cpu.total_pct),
        minute: |minute| Some(minute.cpu),
        scale: Scale::Percent,
        color: theme.accent,
    }
    .show(ui, history, theme);

    if !cores.is_empty() {
        section(ui, tr!(module_load_per_core), theme, |ui| {
            core_meters(ui, cores, efficiency, theme);
        });
    }

    let load = if cpu.load_avg.iter().any(|load| *load > 0.0) {
        let periods = [tr!(popup_load_1), tr!(popup_load_5), tr!(popup_load_15)];
        let fact = |(label, load)| Fact::new(label, format!(tr!(popup_load_fmt), load));
        periods.into_iter().zip(cpu.load_avg).map(fact).collect()
    } else {
        Vec::new()
    };
    let frequency = [
        (tr!(module_all_cores), details.frequency_mhz),
        (tr!(popup_efficiency_cores), hardware.efficiency_mhz),
        (tr!(popup_performance_cores), hardware.performance_mhz),
    ]
    .into_iter()
    .filter_map(|(label, mhz)| Some(Fact::new(label, format!(tr!(module_mhz_fmt), mhz?))))
    .collect();
    let sections = [(tr!(popup_load), load), (tr!(popup_frequency), frequency)];
    fact_sections(ui, &sections, theme);

    TopProcesses {
        amount: |process| Some(Resource::Cpu.used_by(process)),
        unit: Resource::Cpu.unit(),
        whole: 10_000,
        color: theme.accent,
    }
    .show(ui, history, theme);
}

fn core_meters(ui: &mut Ui, cores: &[f32], efficiency: Option<usize>, theme: &Theme) {
    let per_row = pair_columns(ui);
    let named = |index: usize| match efficiency {
        Some(count) if index < count => {
            let label = format!(tr!(module_efficiency_core_fmt), index + 1);
            (label, theme.ok)
        }
        Some(count) => {
            let label = format!(tr!(module_performance_core_fmt), index - count + 1);
            (label, theme.accent2)
        }
        None => (format!(tr!(module_core_fmt), index + 1), theme.accent),
    };
    let split = efficiency.unwrap_or(0);
    let (first, second) = cores.split_at(split);
    for (offset, group) in [(0, first), (split, second)] {
        for (row, pair) in group.chunks(per_row).enumerate() {
            ui.columns(per_row, |columns| {
                for (column, (ui, pct)) in columns.iter_mut().zip(pair).enumerate() {
                    let (label, color) = named(offset + row * per_row + column);
                    meter(ui, &label, &whole_pct(*pct), pct / 100.0, color, theme);
                }
            });
        }
    }
}

fn gpu(ui: &mut Ui, history: &TelemetryHistory, sample: &TelemetrySnapshot, theme: &Theme) {
    let hardware = &sample.hardware;
    if hardware.gpu_pct.is_none() && hardware.gpu_memory_bytes.is_none() {
        no_readings(ui, tr!(module_no_gpu), theme);
        return;
    }
    if let Some(pct) = hardware.gpu_pct {
        Summary {
            title: tr!(activity_gpu).to_owned(),
            note: hardware
                .gpu_memory_bytes
                .map(|bytes| format!(tr!(module_memory_in_use_fmt), format_bytes(bytes)))
                .unwrap_or_default(),
            used_pct: pct,
            parts: vec![Part {
                label: tr!(popup_used),
                value: whole_pct(pct),
                share: pct / 100.0,
                color: theme.accent2,
            }],
            rest: (tr!(popup_idle), whole_pct((100.0 - pct).max(0.0))),
        }
        .show(ui, theme);
        Timeline {
            title: tr!(module_usage_history),
            live: |sample| sample.hardware.gpu_pct,
            minute: |minute| minute.gpu,
            scale: Scale::Percent,
            color: theme.accent2,
        }
        .show(ui, history, theme);
    } else if let Some(bytes) = hardware.gpu_memory_bytes {
        let fact = Fact::new(tr!(activity_gpu_memory), format_bytes(bytes));
        fact_section(ui, tr!(activity_gpu), &[fact], theme);
    }
}

fn memory(ui: &mut Ui, history: &TelemetryHistory, sample: &TelemetrySnapshot, theme: &Theme) {
    let (memory, details) = (&sample.memory, &sample.details);
    if memory.total_bytes == 0 {
        no_readings(ui, tr!(waiting_for_memory_telemetry), theme);
        return;
    }
    let share = |bytes: u64, total: u64| (bytes as f64 / total.max(1) as f64) as f32;
    let part = |label, bytes, color| Part {
        label,
        value: format_bytes(bytes),
        share: share(bytes, memory.total_bytes),
        color,
    };
    let used = memory.used_bytes;
    let parts = match details.wired_bytes.zip(details.compressed_bytes) {
        Some((wired, compressed)) => {
            let app = used.saturating_sub(wired).saturating_sub(compressed);
            vec![
                part(tr!(popup_app_memory), app, theme.accent),
                part(tr!(popup_wired), wired, theme.warn),
                part(tr!(popup_compressed), compressed, theme.danger),
            ]
        }
        None => vec![part(tr!(popup_used), used, theme.accent)],
    };
    let of = |used, total| format!(tr!(popup_of_fmt), format_bytes(used), format_bytes(total));
    Summary {
        title: tr!(physical_ram).to_owned(),
        note: of(used, memory.total_bytes),
        used_pct: memory.used_pct(),
        parts,
        rest: (
            tr!(popup_free),
            format_bytes(memory.total_bytes.saturating_sub(used)),
        ),
    }
    .show(ui, theme);
    Timeline {
        title: tr!(module_usage_history),
        live: |sample| (sample.memory.total_bytes > 0).then(|| sample.memory.used_pct()),
        minute: |minute| Some(minute.memory),
        scale: Scale::Percent,
        color: theme.accent,
    }
    .show(ui, history, theme);

    let pressure = memory.pressure.map(|pressure| {
        let text = match pressure {
            MemoryPressure::Normal => tr!(popup_pressure_normal),
            MemoryPressure::Warning => tr!(popup_pressure_warning),
            MemoryPressure::Critical => tr!(popup_pressure_critical),
        };
        Fact::new(tr!(popup_pressure), text.to_owned()).alert_if(pressure != MemoryPressure::Normal)
    });
    let swap = (memory.swap_total > 0).then(|| {
        Fact::new(tr!(popup_swap), of(memory.swap_used, memory.swap_total))
            .filled(share(memory.swap_used, memory.swap_total))
    });
    let facts: Vec<Fact> = [pressure, swap].into_iter().flatten().collect();
    fact_section(ui, tr!(popup_details), &facts, theme);
    TopProcesses {
        amount: |process| Some(process.effective_memory_bytes()),
        unit: AmountUnit::Bytes,
        whole: memory.total_bytes,
        color: theme.accent,
    }
    .show(ui, history, theme);
}

fn disk(ui: &mut Ui, history: &TelemetryHistory, sample: &TelemetrySnapshot, theme: &Theme) {
    if sample.volumes.is_empty() && sample.details.disk.is_none() {
        no_readings(ui, tr!(waiting_for_volume_telemetry), theme);
        return;
    }
    if !sample.volumes.is_empty() {
        section(ui, tr!(volumes), theme, |ui| {
            for volume in &sample.volumes {
                let share = volume.occupied_bytes() as f64 / volume.total_bytes.max(1) as f64;
                let value = format!(
                    tr!(popup_of_fmt),
                    format_bytes(volume.occupied_bytes()),
                    format_bytes(volume.total_bytes)
                );
                let color = theme.accent;
                meter(ui, &volume.mount_point, &value, share as f32, color, theme);
            }
        });
    }
    if let Some(activity) = sample.details.disk {
        Timeline {
            title: tr!(module_activity_history),
            live: |sample| {
                let disk = sample.details.disk?;
                Some(disk.read_per_sec.saturating_add(disk.written_per_sec) as f32)
            },
            minute: |minute| minute.disk,
            scale: Scale::BytesPerSecond,
            color: theme.accent,
        }
        .show(ui, history, theme);
        let now = vec![
            Fact::new(tr!(popup_read), rate(activity.read_per_sec)),
            Fact::new(tr!(popup_write), rate(activity.written_per_sec)),
        ];
        let totals = vec![
            Fact::new(tr!(popup_total_read), format_bytes(activity.read_bytes)),
            Fact::new(
                tr!(popup_total_written),
                format_bytes(activity.written_bytes),
            ),
        ];
        let sections = [(tr!(activity_disk), now), (tr!(module_totals), totals)];
        fact_sections(ui, &sections, theme);
    }
    let known = |sample: &TelemetrySnapshot| {
        let mut processes = sample.processes.iter();
        processes.any(|process| process.disk_bytes_per_sec.is_some())
    };
    if history.iter().any(known) {
        TopProcesses {
            amount: |process| process.disk_bytes_per_sec,
            unit: AmountUnit::BytesPerSecond,
            whole: 0,
            color: theme.accent,
        }
        .show(ui, history, theme);
    }
}

fn sensor_page(ui: &mut Ui, history: &TelemetryHistory, sample: &TelemetrySnapshot, theme: &Theme) {
    let summary = sensors(sample).map(|panel| panel.facts).unwrap_or_default();
    let readings: Vec<Fact> = sample
        .hardware
        .sensors
        .iter()
        .map(|(name, degrees)| Fact::new(name.as_str(), celsius(*degrees)))
        .collect();
    if summary.is_empty() && readings.is_empty() {
        no_readings(ui, tr!(module_no_sensors), theme);
        return;
    }
    fact_section(ui, tr!(activity_sensors), &summary, theme);
    if sample.details.chip_celsius.is_some() {
        Timeline {
            title: tr!(module_temperature_history),
            live: |sample| sample.details.chip_celsius,
            minute: |minute| minute.temperature,
            scale: Scale::Celsius,
            color: theme.warn,
        }
        .show(ui, history, theme);
    }
    fact_section(ui, tr!(module_temperatures), &readings, theme);
}

fn network(ui: &mut Ui, history: &TelemetryHistory, sample: &TelemetrySnapshot, theme: &Theme) {
    let Some(now) = sample.network else {
        no_readings(ui, tr!(no_network_readings), theme);
        return;
    };
    Timeline {
        title: tr!(module_activity_history),
        live: |sample| Some(sample.network?.per_sec() as f32),
        minute: |minute| minute.network,
        scale: Scale::BytesPerSecond,
        color: theme.ok,
    }
    .show(ui, history, theme);
    let current = vec![
        Fact::new(tr!(popup_download), rate(now.received_per_sec)),
        Fact::new(tr!(popup_upload), rate(now.sent_per_sec)),
    ];
    let totals = vec![
        Fact::new(tr!(popup_received), format_bytes(now.received_bytes)),
        Fact::new(tr!(popup_sent), format_bytes(now.sent_bytes)),
    ];
    let sections = [(tr!(network), current), (tr!(module_totals), totals)];
    fact_sections(ui, &sections, theme);
    if let Some(mut panel) = interfaces(sample) {
        panel.facts.append(&mut panel.folded);
        fact_section(ui, panel.title, &panel.facts, theme);
    }
    TopProcesses {
        amount: |process| process.network.map(|traffic| traffic.per_sec()),
        unit: AmountUnit::BytesPerSecond,
        whole: 0,
        color: theme.ok,
    }
    .show(ui, history, theme);
}

fn battery(ui: &mut Ui, history: &TelemetryHistory, sample: &TelemetrySnapshot, theme: &Theme) {
    let Some(panel) = power(sample) else {
        no_readings(ui, tr!(module_no_battery), theme);
        return;
    };
    if let Some(level) = sample.hardware.battery_pct {
        let pct = f32::from(level);
        Summary {
            title: tr!(activity_battery).to_owned(),
            note: battery_state(sample).unwrap_or_default().to_owned(),
            used_pct: pct,
            parts: vec![Part {
                label: tr!(module_charge),
                value: whole_pct(pct),
                share: pct / 100.0,
                color: theme.ok,
            }],
            rest: (tr!(module_discharged), whole_pct((100.0 - pct).max(0.0))),
        }
        .show(ui, theme);
        Timeline {
            title: tr!(module_charge_history),
            live: |sample| sample.hardware.battery_pct.map(f32::from),
            minute: |minute| minute.battery,
            scale: Scale::Percent,
            color: theme.ok,
        }
        .show(ui, history, theme);
    }
    fact_section(ui, panel.title, &panel.facts, theme);
}

fn bluetooth(ui: &mut Ui, sample: &TelemetrySnapshot, theme: &Theme) {
    let devices = &sample.hardware.bluetooth;
    if devices.is_empty() {
        no_readings(ui, tr!(module_no_bluetooth), theme);
        return;
    }
    section(ui, tr!(module_device_batteries), theme, |ui| {
        for (name, level) in devices {
            let low = *level <= super::LOW_BATTERY_PCT;
            let color = if low { theme.warn } else { theme.ok };
            let pct = f32::from(*level);
            meter(ui, name, &whole_pct(pct), pct / 100.0, color, theme);
        }
    });
}

fn clock(ui: &mut Ui, sample: &TelemetrySnapshot, theme: &Theme) {
    let clocks: Vec<Fact> = sample
        .hardware
        .clocks
        .iter()
        .map(|(zone, time)| Fact::new(zone.as_str(), time.clone()))
        .collect();
    let running = sample
        .details
        .uptime_secs
        .map(|seconds| Fact::new(tr!(popup_uptime), uptime(seconds)));
    if clocks.is_empty() && running.is_none() {
        no_readings(ui, tr!(module_no_clocks), theme);
        return;
    }
    fact_section(ui, tr!(module_clock), &clocks, theme);
    let running: Vec<Fact> = running.into_iter().collect();
    fact_section(ui, tr!(activity_system), &running, theme);
}

fn remote(
    ui: &mut Ui,
    hosts: &HashMap<HostId, HostRuntimeState>,
    theme: &Theme,
) -> Option<OverviewAction> {
    let mut remotes: Vec<_> = hosts
        .iter()
        .filter(|(_, host)| host.profile.is_remote())
        .collect();
    if remotes.is_empty() {
        no_readings(ui, tr!(module_no_remotes), theme);
        return None;
    }
    remotes.sort_by(|a, b| (&a.1.profile.label, a.0).cmp(&(&b.1.profile.label, b.0)));
    let mut action = None;
    for (id, host) in remotes {
        section(ui, &host.profile.label, theme, |ui| {
            let sample = host.telemetry_history.latest();
            ui.horizontal(|ui| {
                connection_badge(ui, host, theme);
                if let Some(sample) = sample {
                    let system =
                        format!(tr!(activity_pair_fmt), sample.host.hostname, sample.host.os);
                    ui.label(RichText::new(system).size(11.5).color(theme.text_dim));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let button = ui.scope_id().with(("open_remote", id));
                    let label = tr!(module_open_host);
                    if pill_button(ui, button, label, false, PillStyle::Subtle, theme).clicked() {
                        ui.data_mut(|data| {
                            data.insert_temp(
                                egui::Id::unique("host_activity_module"),
                                Module::Dashboard,
                            )
                        });
                        action = Some(OverviewAction::JumpTo {
                            host_id: id.clone(),
                            tab: ResourceTab::HostDashboard,
                        });
                    }
                });
            });
            if let Some(sample) = sample {
                ui.add_space(4.0);
                let readings = [
                    (tr!(cpu), sample.cpu.total_pct, theme.accent),
                    (tr!(memory), sample.memory.used_pct(), theme.accent2),
                ];
                for (label, pct, color) in readings {
                    meter(ui, label, &format_pct(pct), pct / 100.0, color, theme);
                }
            }
        });
    }
    action
}

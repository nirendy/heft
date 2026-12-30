mod timeline;

pub(super) use timeline::{Range, Series, Timeline};

use crate::state::HostRuntimeState;
use egui::{RichText, Sense, Ui, Vec2};
use heft_core::Resource;
use heft_core::format::{format_bytes, format_pct};
use heft_core::resources::{
    DiskVolumeInfo, InterfaceActivity, MemoryPressure, TelemetryHistory, TelemetrySnapshot,
};
use heft_ui::readings::{
    Fact, celsius, cpu_parts, memory_parts, pressure_text, resource_color, segments, show_facts,
    uptime_text,
};
use heft_ui::{
    PillStyle, Segment, Theme, card, card_title_font, dim_note, paint_core_grid,
    paint_segmented_bar, pill_button, tr,
};

const HOT_CHIP_CELSIUS: f32 = 95.0;
const LEAST_SUMMARY_HEIGHT: f32 = 36.0;

fn rate(bytes_per_sec: u64) -> String {
    Resource::Network.unit().format(bytes_per_sec)
}

fn amount_of(used: u64, total: u64) -> String {
    format!(tr!(popup_of_fmt), format_bytes(used), format_bytes(total))
}

fn both_ways(down: u64, up: u64) -> String {
    let (down, up) = (format_bytes(down), format_bytes(up));
    format!(tr!(network_down_up_fmt), down = down, up = up)
}

fn frequency(sample: &TelemetrySnapshot) -> Option<Fact> {
    let hardware = &sample.hardware;
    let ghz = |mhz: u64| mhz as f64 / 1000.0;
    let label = tr!(popup_frequency);
    if let Some((slow, fast)) = hardware.efficiency_mhz.zip(hardware.performance_mhz) {
        let value = format!(tr!(reading_core_speeds_fmt), ghz(slow), ghz(fast));
        return Some(Fact::new(label, value).explained(tr!(reading_core_speeds_hint)));
    }
    let mhz = sample.details.frequency_mhz?;
    Some(Fact::new(
        label,
        format!(tr!(popup_frequency_fmt), ghz(mhz)),
    ))
}

fn cpu(sample: &TelemetrySnapshot, theme: &Theme) -> Vec<Fact> {
    let mut facts: Vec<Fact> = cpu_parts(sample, theme)
        .into_iter()
        .map(|part| Fact::new(part.label, format_pct(part.amount)).colored(part.color))
        .collect();
    let load = sample.cpu.load_avg;
    if load.iter().any(|load| *load > 0.0) {
        let value = format!(tr!(activity_load_fmt), load[0], load[1], load[2]);
        facts.push(Fact::new(tr!(popup_load), value).explained(tr!(reading_load_hint)));
    }
    facts.extend(frequency(sample));
    let chip = sample.details.chip_celsius.map(|degrees| {
        Fact::new(tr!(popup_chip), celsius(degrees)).alert_if(degrees >= HOT_CHIP_CELSIUS)
    });
    facts.extend(chip);
    let fan = sample.hardware.fan_rpm;
    facts.extend(fan.map(|rpm| Fact::new(tr!(activity_fan), format!(tr!(activity_rpm_fmt), rpm))));
    facts
}

fn memory(sample: &TelemetrySnapshot, theme: &Theme) -> Vec<Fact> {
    let mut facts: Vec<Fact> = memory_parts(sample, theme)
        .into_iter()
        .map(|part| Fact::new(part.label, format_bytes(part.amount)).colored(part.color))
        .collect();
    let memory = &sample.memory;
    facts.extend(pressure_text(sample).map(|pressure| {
        Fact::new(tr!(popup_pressure), pressure)
            .alert_if(memory.pressure != Some(MemoryPressure::Normal))
    }));
    if memory.swap_total > 0 {
        let swap = amount_of(memory.swap_used, memory.swap_total);
        facts.push(Fact::new(tr!(popup_swap), swap));
    }
    facts
}

fn used_interfaces<'a>(
    history: &TelemetryHistory,
    sample: &'a TelemetrySnapshot,
) -> Vec<&'a InterfaceActivity> {
    let carried = |name: &str| {
        history.iter().any(|earlier| {
            let mut interfaces = earlier.hardware.interfaces.iter();
            interfaces.any(|one| {
                one.name == name && one.received_per_sec.saturating_add(one.sent_per_sec) > 0
            })
        })
    };
    let interfaces = sample.hardware.interfaces.iter();
    interfaces.filter(|one| carried(&one.name)).collect()
}

fn network(history: &TelemetryHistory, sample: &TelemetrySnapshot, theme: &Theme) -> Vec<Fact> {
    let Some(now) = sample.network else {
        return Vec::new();
    };
    let green = resource_color(Resource::Network, theme);
    let mut facts = vec![
        Fact::new(tr!(popup_download), rate(now.received_per_sec)).colored(green),
        Fact::new(tr!(popup_upload), rate(now.sent_per_sec)).colored(theme.accent),
        Fact::new(
            tr!(reading_since_restart),
            both_ways(now.received_bytes, now.sent_bytes),
        ),
    ];
    if !sample.processes.is_empty() {
        let known: u64 = sample
            .processes
            .iter()
            .map(|process| Resource::Network.used_by(process))
            .sum();
        let rest = rate(now.per_sec().saturating_sub(known));
        let fact = Fact::new(tr!(reading_unassigned), rest);
        facts.push(fact.explained(tr!(network_unassigned_hint)));
    }
    let used = used_interfaces(history, sample);
    if let [only] = used.as_slice() {
        facts.push(Fact::new(tr!(reading_interface), only.name.clone()));
    } else {
        facts.extend(used.iter().map(|one| {
            let (down, up) = (rate(one.received_per_sec), rate(one.sent_per_sec));
            let traffic = format!(tr!(network_down_up_fmt), down = down, up = up);
            Fact::new(one.name.as_str(), traffic)
        }));
    }
    for one in used {
        let dropped = one.dropped.unwrap_or(0);
        if one.errors > 0 || dropped > 0 {
            let label = format!(tr!(activity_faults_fmt), one.name);
            let value = format!(tr!(activity_fault_counts_fmt), one.errors, dropped);
            facts.push(Fact::new(label, value).alert_if(true));
        }
    }
    facts
}

fn disk(sample: &TelemetrySnapshot, theme: &Theme) -> Vec<Fact> {
    let mut facts = Vec::new();
    if let Some(disk) = sample.details.disk {
        facts.extend([
            Fact::new(tr!(popup_read), rate(disk.read_per_sec)).colored(theme.accent),
            Fact::new(tr!(popup_write), rate(disk.written_per_sec)).colored(theme.accent2),
            Fact::new(
                tr!(reading_since_restart),
                both_ways(disk.read_bytes, disk.written_bytes),
            )
            .explained(tr!(reading_disk_totals_hint)),
        ]);
    }
    let storage = sample.details.storage_celsius;
    facts.extend(storage.map(|degrees| Fact::new(tr!(popup_storage), celsius(degrees))));
    facts
}

pub(super) fn facts_of(
    resource: Resource,
    history: &TelemetryHistory,
    sample: &TelemetrySnapshot,
    theme: &Theme,
) -> Vec<Fact> {
    match resource {
        Resource::Cpu => cpu(sample, theme),
        Resource::Memory => memory(sample, theme),
        Resource::Network => network(history, sample, theme),
        Resource::Disk => disk(sample, theme),
    }
}

pub(super) fn system(sample: &TelemetrySnapshot) -> Vec<Fact> {
    let (host, brand) = (&sample.host, sample.host.cpu_brand.trim());
    [
        (!brand.is_empty()).then(|| Fact::new(tr!(reading_processor), brand.to_owned())),
        Some(Fact::new(tr!(reading_cores), core_count(sample))),
        Some(Fact::new(
            tr!(memory),
            format_bytes(sample.memory.total_bytes),
        )),
        Some(Fact::new(tr!(reading_system), host.os.clone())),
        sample
            .details
            .uptime_secs
            .map(|seconds| Fact::new(tr!(popup_uptime), uptime_text(seconds))),
        sample
            .hardware
            .processes
            .map(|count| Fact::new(tr!(processes), count.to_string())),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn core_count(sample: &TelemetrySnapshot) -> String {
    let count = sample.host.core_count;
    match sample.details.efficiency_cores.filter(|few| *few < count) {
        Some(few) if few > 0 => format!(tr!(reading_core_split_fmt), count - few, few),
        _ => count.to_string(),
    }
}

pub(super) fn bar_of(
    resource: Resource,
    sample: &TelemetrySnapshot,
    volume: Option<&DiskVolumeInfo>,
    theme: &Theme,
) -> Vec<Segment> {
    match resource {
        Resource::Cpu => segments(&cpu_parts(sample, theme)),
        Resource::Memory => segments(&memory_parts(sample, theme)),
        Resource::Disk => volume
            .map(|volume| Segment {
                share: volume.used_pct() / 100.0,
                color: resource_color(resource, theme),
            })
            .into_iter()
            .collect(),
        Resource::Network => Vec::new(),
    }
}

pub(super) fn show_bar(ui: &mut Ui, segments: &[Segment], theme: &Theme) {
    let size = Vec2::new(ui.available_width(), 6.0);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    if !segments.is_empty() {
        paint_segmented_bar(ui.painter(), area, segments, theme);
    }
}

pub(super) fn timeline_of(resource: Resource, theme: &Theme) -> Timeline {
    let color = resource_color(resource, theme);
    match resource {
        Resource::Cpu => Timeline::percent(Series {
            color,
            live: |sample| Some(sample.cpu.total_pct),
            minute: |minute| Some(minute.cpu),
        }),
        Resource::Memory => Timeline::percent(Series {
            color,
            live: |sample| (sample.memory.total_bytes > 0).then(|| sample.memory.used_pct()),
            minute: |minute| Some(minute.memory),
        }),
        Resource::Network => Timeline::rates([
            Series {
                color,
                live: |sample| Some(sample.network?.received_per_sec as f32),
                minute: |minute| minute.received,
            },
            Series {
                color: theme.accent,
                live: |sample| Some(sample.network?.sent_per_sec as f32),
                minute: |minute| minute.sent,
            },
        ]),
        Resource::Disk => Timeline::rates([
            Series {
                color,
                live: |sample| Some(sample.details.disk?.read_per_sec as f32),
                minute: |minute| minute.read,
            },
            Series {
                color: theme.accent2,
                live: |sample| Some(sample.details.disk?.written_per_sec as f32),
                minute: |minute| minute.written,
            },
        ]),
    }
}

pub(super) fn waiting_for_readings(ui: &mut Ui, host: &HostRuntimeState, theme: &Theme) -> bool {
    let mut wants_retry = false;
    card(ui, theme, |ui| {
        ui.set_min_width(ui.available_width());
        let Some(error) = &host.last_error else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr!(waiting_for_readings));
            });
            return;
        };
        let title = RichText::new(tr!(cannot_get_readings)).font(card_title_font());
        ui.label(title.color(theme.warn));
        dim_note(ui, error, theme);
        ui.add_space(4.0);
        let id = ui.scope_id().with("readings_retry");
        let (label, style) = (tr!(try_again), PillStyle::Primary);
        wants_retry = pill_button(ui, id, label, false, style, theme).clicked();
    });
    wants_retry
}

pub(super) fn fact_columns(ui: &mut Ui, facts: &[Fact], theme: &Theme) {
    let count = facts.len().clamp(1, 2);
    let (left, right) = facts.split_at(facts.len().div_ceil(2));
    ui.spacing_mut().item_spacing.x = 32.0;
    ui.columns(count, |columns| {
        for (ui, facts) in columns.iter_mut().zip([left, right]) {
            show_facts(ui, facts, theme);
        }
    });
}

pub(super) fn resource_summary(
    ui: &mut Ui,
    resource: Resource,
    history: &TelemetryHistory,
    theme: &Theme,
) {
    let Some(sample) = history.latest() else {
        return;
    };
    card(ui, theme, |ui| {
        ui.set_min_size(Vec2::new(ui.available_width(), LEAST_SUMMARY_HEIGHT));
        if resource == Resource::Network && sample.network.is_none() {
            dim_note(ui, tr!(no_network_readings), theme);
            return;
        }
        let facts = facts_of(resource, history, sample, theme);
        fact_columns(ui, &facts, theme);
        if resource == Resource::Cpu {
            ui.add_space(6.0);
            let cores = &sample.cpu.per_core_pct;
            let efficiency = sample.details.efficiency_cores;
            let efficiency = efficiency.filter(|few| (1..cores.len()).contains(few));
            paint_core_grid(ui, cores, efficiency, theme);
        } else if resource == Resource::Memory {
            ui.add_space(6.0);
            show_bar(ui, &bar_of(resource, sample, None, theme), theme);
        }
    });
}

pub fn disk_line(sample: &TelemetrySnapshot, path: &str) -> Option<String> {
    let volume = sample.volume_for_path(path)?;
    let free = format_bytes(volume.available_bytes);
    let mut line = format!(
        tr!(reading_free_of_fmt),
        free,
        format_bytes(volume.total_bytes)
    );
    if let Some(disk) = sample.details.disk {
        let (read, written) = (rate(disk.read_per_sec), rate(disk.written_per_sec));
        line += &format!(tr!(reading_transfer_fmt), read, written);
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_interfaces_are_left_out() {
        let interface = |name: &str, received_per_sec| InterfaceActivity {
            name: name.into(),
            received_per_sec,
            ..Default::default()
        };
        let mut sample = TelemetrySnapshot::default();
        sample.hardware.interfaces = vec![interface("en0", 10), interface("en1", 0)];
        let mut history = TelemetryHistory::new(4);
        history.push(sample.clone());
        sample.timestamp_ms = 1;
        sample.hardware.interfaces[0].received_per_sec = 0;
        history.push(sample.clone());
        let used = used_interfaces(&history, &sample);
        assert_eq!(used.iter().map(|i| &i.name).collect::<Vec<_>>(), ["en0"]);
    }
}

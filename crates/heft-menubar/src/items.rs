use crate::{Look, compact_rate, main_volume};
use heft_core::resources::{DiskVolumeInfo, TelemetrySnapshot};
use heft_core::{HostId, Resource};
use heft_ui::meters::{HostStyle, MeterRule, Panel};
use heft_ui::readings::{DISK_FULL_PCT, low_battery};
use heft_ui::tr;

const LONGEST_NAME: usize = 16;
const QUIET_ITEM: &str = "heft-quiet";
const STACK_ITEM: &str = "heft-hosts";
const FULL_NETWORK_BYTES: f32 = 125_000_000.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub key: String,
    pub style: HostStyle,
    pub hosts: Vec<ItemHost>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemHost {
    pub machine: HostId,
    pub name: Option<String>,
    pub code: String,
    pub meters: Vec<Panel>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MeterText {
    pub caption: String,
    pub value: String,
    pub short: String,
    pub level: f32,
    pub alert: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostReadings {
    pub machine: HostId,
    pub name: Option<String>,
    pub code: String,
    pub answers: bool,
    pub has_battery: bool,
    pub readings: Vec<(Panel, MeterText)>,
}

impl HostReadings {
    pub fn worst(&self) -> Option<&(Panel, MeterText)> {
        let pressure = |(meter, text): &(Panel, MeterText)| match meter {
            Panel::Battery => 1.0 - text.level,
            _ => text.level,
        };
        self.readings.iter().max_by(|one, other| {
            let alerts = one.1.alert.cmp(&other.1.alert);
            alerts.then(pressure(one).total_cmp(&pressure(other)))
        })
    }
}

pub fn items_for(
    look: &Look,
    shows: impl Fn(&HostId, Resource, MeterRule) -> bool,
    show_battery: impl Fn(&HostId) -> bool,
) -> Vec<Item> {
    let mut items = Vec::new();
    let mut remote = Vec::new();
    for shown in &look.machines {
        let id = &shown.machine.id;
        let rules = shown.rules.iter();
        let mut meters: Vec<Panel> = rules
            .filter(|(meter, rule)| shows(id, **meter, **rule))
            .map(|(meter, _)| Panel::Of(*meter))
            .collect();
        if !look.hidden_panels.contains(&Panel::Battery) && show_battery(id) {
            meters.push(Panel::Battery);
        }
        if *id == HostId::LOCAL {
            items.extend(meters.into_iter().map(|meter| Item {
                key: match meter {
                    Panel::Of(resource) => format!("heft-{resource:?}"),
                    _ => format!("heft-{meter:?}"),
                },
                style: HostStyle::NameBeside,
                hosts: vec![ItemHost {
                    machine: id.clone(),
                    name: None,
                    code: String::new(),
                    meters: vec![meter],
                }],
            }));
        } else if !meters.is_empty() {
            remote.push(ItemHost {
                machine: id.clone(),
                name: Some(short_name(&shown.machine.label)),
                code: code_of(&shown.machine.label),
                meters,
            });
        }
    }
    let style = look.host_style;
    if style == HostStyle::Stack && !remote.is_empty() {
        items.push(Item {
            key: STACK_ITEM.into(),
            style,
            hosts: remote,
        });
    } else {
        items.extend(remote.into_iter().map(|host| Item {
            key: format!("heft-{}", host.machine),
            style,
            hosts: vec![host],
        }));
    }
    if items.is_empty() {
        items.push(Item {
            key: QUIET_ITEM.into(),
            style,
            hosts: Vec::new(),
        });
    }
    items
}

fn code_of(name: &str) -> String {
    let number = name.chars().last().filter(char::is_ascii_digit);
    let words: Vec<&str> = name
        .split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let mut initials = words.iter().filter_map(|word| word.chars().next());
    let code: String = match (&words[..], number) {
        (_, Some(number)) => initials.next().into_iter().chain([number]).collect(),
        ([word], None) => word.chars().take(2).collect(),
        _ => initials.take(2).collect(),
    };
    code.to_uppercase()
}

fn short_name(label: &str) -> String {
    if label.chars().count() <= LONGEST_NAME {
        return label.to_owned();
    }
    let kept: String = label.chars().take(LONGEST_NAME - 1).collect();
    format!("{kept}\u{2026}")
}

pub fn text_for(meter: Panel, sample: Option<&TelemetrySnapshot>, look: &Look) -> MeterText {
    let whole = |caption: &str, pct: Option<f32>, alert: bool| {
        let value = pct.map_or_else(
            || tr!(meter_waiting).to_owned(),
            |pct| format!(tr!(meter_pct_fmt), pct),
        );
        MeterText {
            caption: caption.to_owned(),
            short: value.clone(),
            value,
            level: pct.map_or(0.0, |pct| pct.round().clamp(0.0, 100.0) / 100.0),
            alert,
        }
    };
    let percent = |caption: &str, pct: Option<f32>, alert_pct: f32| {
        whole(caption, pct, pct.is_some_and(|pct| pct >= alert_pct))
    };
    match meter {
        Panel::Battery => whole(
            tr!(meter_battery),
            sample.and_then(|s| s.hardware.battery_pct).map(f32::from),
            sample.is_some_and(|s| low_battery(&s.hardware, look.battery_alert_pct)),
        ),
        Panel::Gpu => whole(
            tr!(activity_gpu),
            sample.and_then(|s| s.hardware.gpu_pct),
            false,
        ),
        Panel::Of(Resource::Cpu) => {
            let pct = sample.map(|s| s.cpu.total_pct);
            percent(tr!(meter_cpu), pct, look.cpu_alert_pct)
        }
        Panel::Of(Resource::Memory) => {
            let pct = sample.map(|s| s.memory.used_pct());
            percent(tr!(meter_memory), pct, look.memory_alert_pct)
        }
        Panel::Of(Resource::Disk) => {
            let volume = sample.and_then(main_volume);
            let pct = volume.map(DiskVolumeInfo::used_pct);
            percent(tr!(meter_disk), pct, DISK_FULL_PCT)
        }
        Panel::Of(Resource::Network) => match sample.and_then(|s| s.network) {
            None => whole(tr!(meter_waiting), None, false),
            Some(network) => {
                let (up, down) = (network.sent_per_sec, network.received_per_sec);
                let busier = up.max(down);
                let arrow = if up > down { "↑" } else { "↓" };
                MeterText {
                    caption: compact_rate(up),
                    value: compact_rate(down),
                    short: format!("{arrow} {}", compact_rate(busier).trim_end_matches("iB/s")),
                    level: (busier as f32 / FULL_NETWORK_BYTES * 100.0)
                        .round()
                        .min(100.0)
                        / 100.0,
                    alert: false,
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_ui::ThemeKind;
    use heft_ui::meters::{Machine, MenuBarInput, MenuBarSettings};

    fn look(settings: &MenuBarSettings) -> Look {
        let machine = |id: HostId, label: &str| Machine {
            id,
            label: label.into(),
            lenses: None,
        };
        Look::of(MenuBarInput {
            settings,
            machines: vec![
                machine(HostId::LOCAL, "mac"),
                machine(HostId::ssh("quiet"), "quiet"),
                machine(HostId::ssh("demo"), "a-very-long-server-name"),
            ],
            cpu_alert_pct: 85.0,
            memory_alert_pct: 85.0,
            battery_alert_pct: 20,
            theme: ThemeKind::Obsidian,
        })
    }

    #[test]
    fn a_remote_machine_is_one_named_item() {
        let mut settings = MenuBarSettings::default();
        let server = HostId::ssh("demo");
        for meter in [Resource::Cpu, Resource::Disk] {
            settings.set_rule(&server, meter, Some(MeterRule::default()));
        }
        let gone = HostId::ssh("gone");
        settings.set_rule(&gone, Resource::Cpu, Some(MeterRule::default()));
        let items = items_for(&look(&settings), |_, _, _| true, |_| false);
        assert_eq!(items.len(), Resource::ALL.len() + 1);
        assert!(items[..4].iter().all(|item| item.hosts[0].name.is_none()));
        let host = &items[4].hosts[0];
        assert_eq!(host.machine, server);
        assert_eq!(host.name.as_deref(), Some("a-very-long-ser\u{2026}"));
        assert_eq!(
            host.meters,
            [Panel::Of(Resource::Disk), Panel::Of(Resource::Cpu)]
        );
    }

    #[test]
    fn heft_stays_reachable_when_every_meter_is_quiet() {
        let look = look(&MenuBarSettings::default());
        let quiet = items_for(&look, |_, _, _| false, |_| false);
        assert_eq!(quiet.len(), 1);
        assert!(quiet[0].hosts.is_empty());
        let busy = items_for(&look, |_, meter, _| meter == Resource::Memory, |_| false);
        assert_eq!(busy.len(), 1);
        assert_eq!(busy[0].hosts[0].meters, [Panel::Of(Resource::Memory)]);
    }

    #[test]
    fn a_meter_warns_only_past_its_threshold() {
        let mut look = look(&MenuBarSettings::default());
        let mut sample = TelemetrySnapshot::default();
        sample.cpu.total_pct = 84.0;
        let cpu = text_for(Panel::Of(Resource::Cpu), Some(&sample), &look);
        assert_eq!((cpu.value.as_str(), cpu.alert), ("84%", false));
        look.cpu_alert_pct = 80.0;
        assert!(text_for(Panel::Of(Resource::Cpu), Some(&sample), &look).alert);
        assert!(!text_for(Panel::Of(Resource::Cpu), None, &look).alert);
    }

    #[test]
    fn missing_network_readings_are_not_shown_as_zero() {
        let look = look(&MenuBarSettings::default());
        let sample = TelemetrySnapshot::default();
        let text = text_for(Panel::Of(Resource::Network), Some(&sample), &look);
        assert_eq!((text.caption.as_str(), text.value.as_str()), ("–", "–"));
    }
}

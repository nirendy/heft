use crate::{Look, compact_rate, main_volume};
use heft_core::resources::{DiskVolumeInfo, TelemetrySnapshot};
use heft_core::{HostId, Resource};
use heft_ui::meters::{MeterRule, Panel};
use heft_ui::readings::{DISK_FULL_PCT, low_battery};
use heft_ui::tr;

const LONGEST_NAME: usize = 16;
const QUIET_ITEM: &str = "heft-quiet";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub key: String,
    pub machine: HostId,
    pub name: Option<String>,
    pub meters: Vec<Panel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeterText {
    pub caption: String,
    pub value: String,
    pub alert: bool,
}

pub fn items_for(
    look: &Look,
    shows: impl Fn(&HostId, Resource, MeterRule) -> bool,
    show_battery: impl Fn(&HostId) -> bool,
) -> Vec<Item> {
    let mut items = Vec::new();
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
                machine: id.clone(),
                name: None,
                meters: vec![meter],
            }));
        } else if !meters.is_empty() {
            items.push(Item {
                key: format!("heft-{id}"),
                machine: id.clone(),
                name: Some(short_name(&shown.machine.label)),
                meters,
            });
        }
    }
    if items.is_empty() {
        items.push(Item {
            key: QUIET_ITEM.into(),
            machine: HostId::LOCAL,
            name: None,
            meters: Vec::new(),
        });
    }
    items
}

fn short_name(label: &str) -> String {
    if label.chars().count() <= LONGEST_NAME {
        return label.to_owned();
    }
    let kept: String = label.chars().take(LONGEST_NAME - 1).collect();
    format!("{kept}\u{2026}")
}

pub fn text_for(meter: Panel, sample: Option<&TelemetrySnapshot>, look: &Look) -> MeterText {
    let waiting = || tr!(meter_waiting).to_owned();
    let percent = |caption: &str, pct: Option<f32>, alert_pct: f32| MeterText {
        caption: caption.to_owned(),
        value: pct.map_or_else(waiting, |pct| format!(tr!(meter_pct_fmt), pct)),
        alert: pct.is_some_and(|pct| pct >= alert_pct),
    };
    match meter {
        Panel::Battery => MeterText {
            caption: tr!(meter_battery).to_owned(),
            value: sample
                .and_then(|s| s.hardware.battery_pct)
                .map_or_else(waiting, |pct| format!(tr!(activity_whole_pct_fmt), pct)),
            alert: sample.is_some_and(|s| low_battery(&s.hardware, look.battery_alert_pct)),
        },
        Panel::Gpu => MeterText {
            caption: tr!(activity_gpu).to_owned(),
            value: sample
                .and_then(|s| s.hardware.gpu_pct)
                .map_or_else(waiting, |pct| format!(tr!(meter_pct_fmt), pct)),
            alert: false,
        },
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
        Panel::Of(Resource::Network) => {
            let network = sample.and_then(|s| s.network);
            let rate = |pick: fn(&heft_core::resources::NetworkSnapshot) -> u64| {
                network
                    .as_ref()
                    .map(pick)
                    .map_or_else(waiting, compact_rate)
            };
            MeterText {
                caption: rate(|n| n.sent_per_sec),
                value: rate(|n| n.received_per_sec),
                alert: false,
            }
        }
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
        assert!(items[..4].iter().all(|item| item.name.is_none()));
        assert_eq!(items[4].machine, server);
        assert_eq!(items[4].name.as_deref(), Some("a-very-long-ser\u{2026}"));
        assert_eq!(
            items[4].meters,
            [Panel::Of(Resource::Disk), Panel::Of(Resource::Cpu)]
        );
    }

    #[test]
    fn heft_stays_reachable_when_every_meter_is_quiet() {
        let look = look(&MenuBarSettings::default());
        let quiet = items_for(&look, |_, _, _| false, |_| false);
        assert_eq!(quiet.len(), 1);
        assert!(quiet[0].meters.is_empty());
        let busy = items_for(&look, |_, meter, _| meter == Resource::Memory, |_| false);
        assert_eq!(busy.len(), 1);
        assert_eq!(busy[0].meters, [Panel::Of(Resource::Memory)]);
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

use crate::settings::Meter;
use crate::{Look, compact_rate, main_volume};
use heft_core::HostId;
use heft_core::resources::{DiskVolumeInfo, TelemetrySnapshot};
use heft_ui::tr;

const DISK_ALERT_PCT: f32 = 95.0;
const LONGEST_NAME: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub key: String,
    pub machine: HostId,
    pub name: Option<String>,
    pub meters: Vec<Meter>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeterText {
    pub caption: String,
    pub value: String,
    pub alert: bool,
}

pub fn items_for(look: &Look) -> Vec<Item> {
    let mut items = Vec::new();
    for shown in &look.machines {
        let id = &shown.machine.id;
        if *id == HostId::LOCAL {
            items.extend(shown.meters.iter().map(|meter| Item {
                key: format!("heft-{meter:?}"),
                machine: id.clone(),
                name: None,
                meters: vec![*meter],
            }));
        } else {
            items.push(Item {
                key: format!("heft-{id}"),
                machine: id.clone(),
                name: Some(short_name(&shown.machine.label)),
                meters: shown.meters.iter().copied().collect(),
            });
        }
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

pub fn text_for(meter: Meter, sample: Option<&TelemetrySnapshot>, look: &Look) -> MeterText {
    let waiting = || tr!(meter_waiting).to_owned();
    let percent = |caption: &str, pct: Option<f32>, alert_pct: f32| MeterText {
        caption: caption.to_owned(),
        value: pct.map_or_else(waiting, |pct| format!(tr!(meter_pct_fmt), pct)),
        alert: pct.is_some_and(|pct| pct >= alert_pct),
    };
    match meter {
        Meter::Cpu => {
            let pct = sample.map(|s| s.cpu.total_pct);
            percent(tr!(meter_cpu), pct, look.cpu_alert_pct)
        }
        Meter::Memory => {
            let pct = sample.map(|s| s.memory.used_pct());
            percent(tr!(meter_memory), pct, look.memory_alert_pct)
        }
        Meter::Disk => {
            let volume = sample.and_then(main_volume);
            let pct = volume.map(DiskVolumeInfo::used_pct);
            percent(tr!(meter_disk), pct, DISK_ALERT_PCT)
        }
        Meter::Network => {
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
    use crate::{Machine, MenuBarInput, MenuBarSettings};
    use heft_ui::ThemeKind;
    use std::collections::BTreeSet;

    fn look(settings: &MenuBarSettings) -> Look {
        let machine = |id: HostId, label: &str| Machine {
            id,
            label: label.into(),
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
            theme: ThemeKind::Obsidian,
        })
    }

    #[test]
    fn a_remote_machine_is_one_named_item() {
        let mut settings = MenuBarSettings::default();
        let server = HostId::ssh("demo");
        let chosen = BTreeSet::from([Meter::Cpu, Meter::Disk]);
        settings.machines.insert(server.clone(), chosen);
        settings
            .machines
            .insert(HostId::ssh("gone"), Meter::ALL.into());
        let items = items_for(&look(&settings));
        assert_eq!(items.len(), Meter::ALL.len() + 1);
        assert!(items[..4].iter().all(|item| item.name.is_none()));
        assert_eq!(items[4].machine, server);
        assert_eq!(items[4].name.as_deref(), Some("a-very-long-ser\u{2026}"));
        assert_eq!(items[4].meters, [Meter::Cpu, Meter::Disk]);
    }

    #[test]
    fn a_meter_warns_only_past_its_threshold() {
        let mut look = look(&MenuBarSettings::default());
        let mut sample = TelemetrySnapshot::default();
        sample.cpu.total_pct = 84.0;
        let cpu = text_for(Meter::Cpu, Some(&sample), &look);
        assert_eq!((cpu.value.as_str(), cpu.alert), ("84%", false));
        look.cpu_alert_pct = 80.0;
        assert!(text_for(Meter::Cpu, Some(&sample), &look).alert);
        assert!(!text_for(Meter::Cpu, None, &look).alert);
    }

    #[test]
    fn missing_network_readings_are_not_shown_as_zero() {
        let look = look(&MenuBarSettings::default());
        let sample = TelemetrySnapshot::default();
        let text = text_for(Meter::Network, Some(&sample), &look);
        assert_eq!((text.caption.as_str(), text.value.as_str()), ("–", "–"));
    }
}

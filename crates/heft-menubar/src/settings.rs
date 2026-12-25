use egui::{DragValue, RichText, Ui};
use heft_core::HostId;
use heft_ui::{PillStyle, Theme, card, pill_button, setting_row, toggle_switch, tr};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Meter {
    Cpu,
    Memory,
    Disk,
    Network,
}

impl Meter {
    pub const ALL: [Self; 4] = [Self::Cpu, Self::Memory, Self::Disk, Self::Network];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => tr!(cpu),
            Self::Memory => tr!(memory),
            Self::Disk => tr!(disk),
            Self::Network => tr!(network),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub id: HostId,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuBarSettings {
    pub enabled: bool,
    pub machines: BTreeMap<HostId, BTreeSet<Meter>>,
    pub interval_ms: u64,
    pub remote_interval_ms: u64,
    pub window_at_start: bool,
}

impl Default for MenuBarSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            machines: BTreeMap::from([(HostId::LOCAL, Meter::ALL.into())]),
            interval_ms: 2000,
            remote_interval_ms: 5000,
            window_at_start: true,
        }
    }
}

impl MenuBarSettings {
    pub fn shows(&self, machine: &HostId, meter: Meter) -> bool {
        self.machines
            .get(machine)
            .is_some_and(|meters| meters.contains(&meter))
    }

    fn toggle(&mut self, machine: &HostId, meter: Meter) {
        let meters = self.machines.entry(machine.clone()).or_default();
        if !meters.remove(&meter) {
            meters.insert(meter);
        }
        self.machines.retain(|_, meters| !meters.is_empty());
        if self.machines.is_empty() {
            self.machines
                .insert(machine.clone(), BTreeSet::from([meter]));
        }
    }

    pub(crate) fn interval(&self, machine: &HostId) -> Duration {
        Duration::from_millis(if *machine == HostId::LOCAL {
            self.interval_ms.max(500)
        } else {
            self.remote_interval_ms.max(1000)
        })
    }
}

pub fn render_settings_card(
    ui: &mut Ui,
    settings: &mut MenuBarSettings,
    machines: &[Machine],
    theme: &Theme,
) -> bool {
    let before = settings.clone();
    card(ui, theme, |ui| {
        ui.label(
            RichText::new(tr!(menu_bar))
                .size(14.0)
                .strong()
                .color(theme.text),
        );
        ui.separator();
        let (title, note) = (tr!(menu_bar_show), tr!(menu_bar_show_note));
        setting_row(ui, title, note, theme, |ui| {
            toggle_switch(ui, &mut settings.enabled, theme);
        });
        if !settings.enabled {
            return;
        }
        ui.separator();
        let note = tr!(menu_bar_machines_note);
        setting_row(ui, tr!(menu_bar_machines), note, theme, |_| {});
        for machine in machines {
            setting_row(ui, &machine.label, "", theme, |ui| {
                for meter in Meter::ALL.into_iter().rev() {
                    let shown = settings.shows(&machine.id, meter);
                    let id = ui.scope_id().with((machine.id.as_str(), meter));
                    let style = PillStyle::Subtle;
                    if pill_button(ui, id, meter.label(), shown, style, theme).clicked() {
                        settings.toggle(&machine.id, meter);
                    }
                }
            });
        }
        let every = |ui: &mut Ui, title: &str, note: &str, ms: &mut u64, least: u64| {
            ui.separator();
            setting_row(ui, title, note, theme, |ui| {
                ui.add(
                    DragValue::new(ms)
                        .range(least..=60_000)
                        .speed(100)
                        .suffix(tr!(ms)),
                );
            });
        };
        let (title, note) = (tr!(menu_bar_interval), tr!(menu_bar_interval_note));
        every(ui, title, note, &mut settings.interval_ms, 500);
        let title = tr!(menu_bar_remote_interval);
        let note = tr!(menu_bar_remote_interval_note);
        every(ui, title, note, &mut settings.remote_interval_ms, 1000);
        ui.separator();
        let title = tr!(menu_bar_window_at_start);
        let note = tr!(menu_bar_window_at_start_note);
        setting_row(ui, title, note, theme, |ui| {
            toggle_switch(ui, &mut settings.window_at_start, theme);
        });
    });
    *settings != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_machine_keeps_its_own_meters() {
        let server = HostId::ssh("demo");
        let mut settings = MenuBarSettings::default();
        settings.toggle(&server, Meter::Cpu);
        settings.toggle(&HostId::LOCAL, Meter::Disk);
        let text = serde_yaml_ng::to_string(&settings).unwrap();
        let loaded: MenuBarSettings = serde_yaml_ng::from_str(&text).unwrap();
        assert_eq!(loaded, settings);
        assert!(loaded.shows(&server, Meter::Cpu) && !loaded.shows(&server, Meter::Disk));
        assert!(!loaded.shows(&HostId::LOCAL, Meter::Disk));
        settings.toggle(&server, Meter::Cpu);
        assert!(!settings.machines.contains_key(&server));
    }

    #[test]
    fn the_last_meter_stays() {
        let mut settings = MenuBarSettings::default();
        for meter in Meter::ALL {
            settings.toggle(&HostId::LOCAL, meter);
        }
        assert_eq!(settings.machines[&HostId::LOCAL].len(), 1);
    }
}

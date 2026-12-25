use crate::{PillStyle, Theme, ThemeKind, card, pill_button, setting_row, toggle_switch, tr};
use egui::{DragValue, Popup, PopupCloseBehavior, RichText, Ui};
use heft_core::HostId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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

    fn unit(self) -> &'static str {
        match self {
            Self::Cpu | Self::Memory | Self::Disk => tr!(percent_unit),
            Self::Network => tr!(megabytes_per_second),
        }
    }

    fn suggested_limit(self) -> u32 {
        match self {
            Self::Cpu => 80,
            Self::Memory => 85,
            Self::Disk => 90,
            Self::Network => 5,
        }
    }

    fn highest_limit(self) -> u32 {
        match self {
            Self::Cpu | Self::Memory | Self::Disk => 100,
            Self::Network => 10_000,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeterRule {
    pub above: Option<u32>,
}

pub type HostMeters = BTreeMap<Meter, MeterRule>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    pub id: HostId,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuBarSettings {
    pub enabled: bool,
    pub hosts: BTreeMap<HostId, HostMeters>,
    pub interval_ms: u64,
    pub remote_interval_ms: u64,
    pub window_at_start: bool,
}

impl Default for MenuBarSettings {
    fn default() -> Self {
        let every_meter = Meter::ALL.map(|meter| (meter, MeterRule::default()));
        Self {
            enabled: true,
            hosts: BTreeMap::from([(HostId::LOCAL, every_meter.into())]),
            interval_ms: 2000,
            remote_interval_ms: 5000,
            window_at_start: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuBarRequest {
    Open {
        machine: HostId,
        meter: Meter,
        search: Option<String>,
    },
    Follow {
        machine: HostId,
        meter: Meter,
        rule: Option<MeterRule>,
    },
    Settings,
}

pub struct MenuBarInput<'a> {
    pub settings: &'a MenuBarSettings,
    pub machines: Vec<Machine>,
    pub cpu_alert_pct: f32,
    pub memory_alert_pct: f32,
    pub theme: ThemeKind,
}

pub trait MenuBar {
    fn follow(&self, input: MenuBarInput<'_>);
    fn requests(&self) -> Vec<MenuBarRequest>;
    fn declare_popup(&self, ctx: &egui::Context);
    fn hide_window(&self);
    fn leave_dock(&self);
}

impl MenuBarSettings {
    pub fn rule(&self, host: &HostId, meter: Meter) -> Option<MeterRule> {
        self.hosts.get(host)?.get(&meter).copied()
    }

    pub fn set_rule(&mut self, host: &HostId, meter: Meter, rule: Option<MeterRule>) {
        let meters = self.hosts.entry(host.clone()).or_default();
        match rule {
            Some(rule) => meters.insert(meter, rule),
            None => meters.remove(&meter),
        };
        self.hosts.retain(|_, meters| !meters.is_empty());
    }

    pub fn interval(&self, machine: &HostId) -> Duration {
        Duration::from_millis(if *machine == HostId::LOCAL {
            self.interval_ms.max(500)
        } else {
            self.remote_interval_ms.max(1000)
        })
    }
}

fn limit_text(meter: Meter, limit: u32) -> String {
    format!(tr!(meter_limit_fmt), limit = limit, unit = meter.unit())
}

pub fn rule_editor(
    ui: &mut Ui,
    meter: Meter,
    rule: Option<MeterRule>,
    theme: &Theme,
) -> Option<Option<MeterRule>> {
    let limit = rule.and_then(|rule| rule.above);
    let mut chosen = None;
    let id = ui.scope_id().with(("meter_rule", meter));
    let choices = [
        (tr!(meter_off), rule.is_none(), None),
        (
            tr!(meter_always),
            rule.is_some() && limit.is_none(),
            Some(MeterRule::default()),
        ),
        (
            tr!(meter_only_above),
            limit.is_some(),
            Some(MeterRule {
                above: Some(limit.unwrap_or(meter.suggested_limit())),
            }),
        ),
    ];
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (label, active, choice) in choices {
            let clicked = pill_button(ui, id.with(label), label, active, PillStyle::Ghost, theme);
            if clicked.clicked() && !active {
                chosen = Some(choice);
            }
        }
        if let Some(mut limit) = limit {
            let value = DragValue::new(&mut limit)
                .range(1..=meter.highest_limit())
                .speed(0.5)
                .suffix(meter.unit());
            if ui.add(value).changed() {
                chosen = Some(Some(MeterRule { above: Some(limit) }));
            }
        }
    });
    chosen
}

pub fn render_meter_menu(
    ui: &mut Ui,
    settings: &mut MenuBarSettings,
    host: &HostId,
    meter: Meter,
    theme: &Theme,
) -> bool {
    let title = RichText::new(tr!(meter_show)).size(11.0);
    ui.label(title.color(theme.text_dim));
    let chosen = rule_editor(ui, meter, settings.rule(host, meter), theme);
    if let Some(rule) = chosen {
        settings.set_rule(host, meter, rule);
    }
    chosen.is_some()
}

pub fn render_host_meters(
    ui: &mut Ui,
    settings: &mut MenuBarSettings,
    host: &HostId,
    theme: &Theme,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.set_min_height(26.0);
        let title = RichText::new(tr!(menu_bar)).size(11.0);
        ui.label(title.color(theme.text_dim))
            .on_hover_text(tr!(host_meters_hint));
        for meter in Meter::ALL {
            let rule = settings.rule(host, meter);
            let label = match rule.and_then(|rule| rule.above) {
                Some(limit) => format!("{} {}", meter.label(), limit_text(meter, limit)),
                None => meter.label().to_owned(),
            };
            let id = ui.scope_id().with(("host_meter", host.as_str(), meter));
            let style = PillStyle::Subtle;
            let button = pill_button(ui, id, &label, rule.is_some(), style, theme);
            Popup::menu(&button)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| changed |= render_meter_menu(ui, settings, host, meter, theme));
        }
    });
    changed
}

pub enum SettingsCardAction {
    Changed,
    ChooseMeters,
}

pub fn render_settings_card(
    ui: &mut Ui,
    settings: &mut MenuBarSettings,
    theme: &Theme,
) -> Option<SettingsCardAction> {
    let before = settings.clone();
    let mut choose_meters = false;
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
        let (title, note) = (tr!(menu_bar_meters), tr!(menu_bar_meters_note));
        setting_row(ui, title, note, theme, |ui| {
            let id = ui.scope_id().with("choose_meters");
            let (label, style) = (tr!(menu_bar_choose_meters), PillStyle::Subtle);
            choose_meters = pill_button(ui, id, label, false, style, theme).clicked();
        });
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
    if choose_meters {
        Some(SettingsCardAction::ChooseMeters)
    } else {
        (*settings != before).then_some(SettingsCardAction::Changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_host_keeps_its_own_rules() {
        let server = HostId::ssh("demo");
        let busy = Some(MeterRule { above: Some(80) });
        let mut settings = MenuBarSettings::default();
        settings.set_rule(&server, Meter::Cpu, busy);
        settings.set_rule(&HostId::LOCAL, Meter::Disk, None);
        let text = serde_yaml_ng::to_string(&settings).unwrap();
        assert!(text.contains("above: 80"));
        let loaded: MenuBarSettings = serde_yaml_ng::from_str(&text).unwrap();
        assert_eq!(loaded, settings);
        assert_eq!(loaded.rule(&server, Meter::Cpu), busy);
        assert_eq!(loaded.rule(&server, Meter::Disk), None);
        let always = Some(MeterRule::default());
        assert_eq!(loaded.rule(&HostId::LOCAL, Meter::Cpu), always);
        assert_eq!(loaded.rule(&HostId::LOCAL, Meter::Disk), None);
        settings.set_rule(&server, Meter::Cpu, None);
        assert!(!settings.hosts.contains_key(&server));
    }
}

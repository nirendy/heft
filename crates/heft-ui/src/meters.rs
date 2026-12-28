use crate::readings::resource_icon;
use crate::{
    IconKind, PillStyle, Theme, ThemeKind, card, icon_pill_button, pill_button, setting_row,
    toggle_switch, tr,
};
use egui::{DragValue, Popup, PopupCloseBehavior, RichText, Ui};
use heft_core::resources::{HardwareSnapshot, TelemetrySnapshot};
use heft_core::{HostId, Resource};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

fn unit(meter: Resource) -> &'static str {
    match meter {
        Resource::Disk | Resource::Cpu | Resource::Memory => tr!(percent_unit),
        Resource::Network => tr!(mebibytes_per_second),
    }
}

fn suggested_limit(meter: Resource) -> u32 {
    match meter {
        Resource::Disk => 90,
        Resource::Cpu => 80,
        Resource::Memory => 85,
        Resource::Network => 5,
    }
}

fn highest_limit(meter: Resource) -> u32 {
    match meter {
        Resource::Disk | Resource::Cpu | Resource::Memory => 100,
        Resource::Network => 10_000,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MeterRule {
    pub above: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Panel {
    Gpu,
    Battery,
    #[serde(untagged)]
    Of(Resource),
}

impl Panel {
    pub const ALL: [Self; 6] = [
        Self::Of(Resource::Disk),
        Self::Of(Resource::Cpu),
        Self::Of(Resource::Memory),
        Self::Of(Resource::Network),
        Self::Gpu,
        Self::Battery,
    ];

    pub fn resource(self) -> Option<Resource> {
        match self {
            Self::Of(resource) => Some(resource),
            Self::Gpu | Self::Battery => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Of(resource) => resource.label(),
            Self::Gpu => tr!(activity_gpu),
            Self::Battery => tr!(activity_battery),
        }
    }

    pub fn icon(self) -> IconKind {
        match self {
            Self::Of(resource) => resource_icon(resource),
            Self::Gpu => IconKind::Palette,
            Self::Battery => IconKind::Pulse,
        }
    }

    pub fn is_reported_by(self, hardware: &HardwareSnapshot) -> bool {
        match self {
            Self::Of(_) => true,
            Self::Gpu => hardware.gpu_pct.is_some() || !hardware.gpus.is_empty(),
            Self::Battery => hardware.battery_pct.is_some() || !hardware.bluetooth.is_empty(),
        }
    }
}

pub type HostMeters = BTreeMap<Resource, MeterRule>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkChoice {
    pub lens: String,
    pub mark: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkTotal {
    pub mark: Option<String>,
    pub amount: u64,
}

pub trait MeterLenses: Send + Sync {
    fn names(&self, meter: Resource) -> Vec<String>;
    fn totals(
        &self,
        lens: &str,
        meter: Resource,
        sample: Option<&TelemetrySnapshot>,
    ) -> Option<Arc<[MarkTotal]>>;
}

#[derive(Clone)]
pub struct SharedLenses(pub Arc<dyn MeterLenses>);

impl PartialEq for SharedLenses {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for SharedLenses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharedLenses")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    pub id: HostId,
    pub label: String,
    pub lenses: Option<SharedLenses>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MenuBarSettings {
    pub enabled: bool,
    pub hosts: BTreeMap<HostId, HostMeters>,
    pub interval_ms: u64,
    pub remote_interval_ms: u64,
    pub window_at_start: bool,
    pub group_by: BTreeMap<Resource, String>,
    pub hidden_panels: BTreeSet<Panel>,
}

impl Default for MenuBarSettings {
    fn default() -> Self {
        let every_meter = Resource::ALL.map(|meter| (meter, MeterRule::default()));
        Self {
            enabled: true,
            hosts: BTreeMap::from([(HostId::LOCAL, every_meter.into())]),
            interval_ms: 2000,
            remote_interval_ms: 5000,
            window_at_start: true,
            group_by: BTreeMap::new(),
            hidden_panels: BTreeSet::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuBarRequest {
    Open {
        machine: HostId,
        panel: Panel,
        search: Option<String>,
        mark: Option<MarkChoice>,
    },
    Follow {
        machine: HostId,
        meter: Resource,
        rule: Option<MeterRule>,
    },
    GroupBy {
        meter: Resource,
        lens: Option<String>,
    },
    LoadDisk(HostId),
    Snapshot(HostId),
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
    pub fn rule(&self, host: &HostId, meter: Resource) -> Option<MeterRule> {
        self.hosts.get(host)?.get(&meter).copied()
    }

    pub fn set_rule(&mut self, host: &HostId, meter: Resource, rule: Option<MeterRule>) {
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

fn limit_text(meter: Resource, limit: u32) -> String {
    format!(tr!(meter_limit_fmt), limit = limit, unit = unit(meter))
}

pub fn rule_editor(
    ui: &mut Ui,
    meter: Resource,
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
                above: Some(limit.unwrap_or(suggested_limit(meter))),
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
                .range(1..=highest_limit(meter))
                .speed(0.5)
                .suffix(unit(meter));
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
    meter: Resource,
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

pub fn host_meters_button(
    ui: &mut Ui,
    settings: &mut MenuBarSettings,
    host: &HostId,
    theme: &Theme,
) -> bool {
    let shown = settings.hosts.get(host).map_or(0, HostMeters::len);
    let id = ui.scope_id().with(("host_meters_button", host.as_str()));
    let label = if shown == 0 {
        tr!(menu_bar).to_owned()
    } else {
        format!(tr!(menu_bar_count_fmt), shown)
    };
    let style = PillStyle::Subtle;
    let button = icon_pill_button(ui, id, IconKind::MenuBar, &label, false, style, theme)
        .on_hover_text(tr!(host_meters_hint));
    let mut changed = false;
    Popup::menu(&button)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let title = RichText::new(tr!(meter_show)).size(11.0);
            ui.label(title.color(theme.text_dim));
            egui::Grid::new(id.with("rules")).show(ui, |ui| {
                for meter in Resource::ALL {
                    ui.horizontal(|ui| {
                        ui.set_min_height(26.0);
                        ui.label(RichText::new(meter.label()).color(theme.text));
                    });
                    if let Some(rule) = rule_editor(ui, meter, settings.rule(host, meter), theme) {
                        settings.set_rule(host, meter, rule);
                        changed = true;
                    }
                    ui.end_row();
                }
            });
        });
    changed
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
        for meter in Resource::ALL {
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
        ui.separator();
        let (title, note) = (tr!(menu_bar_panels), tr!(menu_bar_panels_note));
        setting_row(ui, title, note, theme, |ui| {
            for panel in Panel::ALL.into_iter().rev() {
                let id = ui.scope_id().with(("panel_tab", panel));
                let shown = !settings.hidden_panels.contains(&panel);
                let style = PillStyle::Subtle;
                if pill_button(ui, id, panel.label(), shown, style, theme).clicked()
                    && !settings.hidden_panels.remove(&panel)
                {
                    settings.hidden_panels.insert(panel);
                }
            }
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
        settings.set_rule(&server, Resource::Cpu, busy);
        settings.set_rule(&HostId::LOCAL, Resource::Disk, None);
        settings.hidden_panels = [Panel::Gpu, Panel::Of(Resource::Cpu)].into();
        let text = serde_yaml_ng::to_string(&settings).unwrap();
        assert!(text.contains("above: 80"));
        let loaded: MenuBarSettings = serde_yaml_ng::from_str(&text).unwrap();
        assert_eq!(loaded, settings);
        assert_eq!(loaded.rule(&server, Resource::Cpu), busy);
        assert_eq!(loaded.rule(&server, Resource::Disk), None);
        let always = Some(MeterRule::default());
        assert_eq!(loaded.rule(&HostId::LOCAL, Resource::Cpu), always);
        assert_eq!(loaded.rule(&HostId::LOCAL, Resource::Disk), None);
        settings.set_rule(&server, Resource::Cpu, None);
        assert!(!settings.hosts.contains_key(&server));
    }
}

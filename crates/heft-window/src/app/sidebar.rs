use super::HeftApp;
use super::menu_bar::meter_menu;
use crate::state::{HostRuntimeState, ResourceTab, SettingsSection};
use egui::{
    Align, Align2, Color32, FontId, Layout, Popup, PopupCloseBehavior, Pos2, Rect, Response,
    RichText, Ui, UiBuilder, Vec2,
};
use heft_core::format::format_bytes;
use heft_core::resources::TelemetryDetail;
use heft_core::{HostId, Resource};
use heft_remote::AgentStatus;
use heft_ui::meters::{MenuBarSettings, Panel};
use heft_ui::readings::{DISK_FULL_PCT, disk_alert, low_battery};
use heft_ui::{
    IconKind, Theme, button_info, dim_note, icon_button, paint_icon, selectable_cell,
    selectable_row, tr, truncate_text,
};
use std::collections::BTreeSet;

const HOST_HEIGHT: f32 = 26.0;
const READING_HEIGHT: f32 = 22.0;
const READINGS_IN_LINE: usize = 5;
const NETWORK_WIDTH: f32 = 48.0;
const READING_GAP: f32 = 2.0;
const OPTIONS_SIZE: f32 = 18.0;
const OPTIONS_WIDTH: f32 = 230.0;
const BUSY_CPU_PCT: f32 = 70.0;
const BUSY_MEMORY_PCT: f32 = 75.0;

enum Choice {
    Toggle(HostId),
    Open(HostId, ResourceTab),
    Meters(MenuBarSettings),
    Readings(Vec<HostId>, BTreeSet<Panel>),
    HostSettings,
}

struct Reading {
    short: String,
    full: String,
    alert: Option<Color32>,
    is_urgent: bool,
}

impl Reading {
    fn new(short: String, full: String) -> Self {
        Self {
            short,
            full,
            alert: None,
            is_urgent: false,
        }
    }

    fn percent(pct: f32) -> Self {
        Self::new(format!("{pct:.0}"), format!(tr!(meter_pct_fmt), pct))
    }

    fn limited(pct: f32, busy: f32, limit: f32, theme: &Theme) -> Self {
        let is_urgent = pct >= limit;
        let warning = (pct >= busy).then_some(theme.warn);
        Self {
            alert: if is_urgent {
                Some(theme.danger)
            } else {
                warning
            },
            is_urgent,
            ..Self::percent(pct)
        }
    }
}

fn short_bytes(bytes: u64) -> String {
    let mut amount = bytes as f64 / 1024.0;
    let mut unit = "K";
    for larger in ["M", "G", "T"] {
        if amount < 999.5 {
            break;
        }
        amount /= 1024.0;
        unit = larger;
    }
    if amount < 9.95 && unit != "K" {
        format!("{amount:.1}{unit}")
    } else {
        format!("{amount:.0}{unit}")
    }
}

fn agent_color(status: &AgentStatus, theme: &Theme) -> Option<Color32> {
    match status {
        AgentStatus::Ready(_) => Some(theme.ok),
        AgentStatus::Installing(_) => Some(theme.accent),
        AgentStatus::Outdated(_) | AgentStatus::Missing(Some(_)) | AgentStatus::Unreachable(_) => {
            Some(theme.warn)
        }
        AgentStatus::Unknown | AgentStatus::Missing(None) => None,
    }
}

fn group_heading(ui: &mut Ui, label: &str, theme: &Theme) {
    ui.separator();
    let text = RichText::new(label).strong().size(12.0);
    ui.add(egui::Label::new(text.color(theme.text_dim)).truncate())
        .on_hover_text(label);
}

fn reading_cell(
    ui: &mut Ui,
    panel: Panel,
    reading: Option<&Reading>,
    width: f32,
    active: bool,
    theme: &Theme,
) -> Response {
    let cell = selectable_cell(ui, Vec2::new(width, READING_HEIGHT), active, theme);
    let full = reading.map_or(tr!(no_readings), |reading| &reading.full);
    let spoken = format!(tr!(popup_metric_fmt), panel.label(), full);
    cell.widget_info(|| button_info(true, active, &spoken));
    let lit = active || cell.hovered();
    let icon_color = match (active, lit) {
        (true, _) => theme.accent,
        (false, true) => theme.text,
        (false, false) => theme.text_faint,
    };
    let area = cell.rect;
    let icon = Pos2::new(area.left() + 7.0, area.center().y);
    let icon = Rect::from_center_size(icon, Vec2::splat(12.0));
    paint_icon(ui.painter(), icon, panel.icon(), icon_color, 1.2);
    let (text, color) = match reading {
        Some(reading) if lit => (reading.short.clone(), reading.alert.unwrap_or(theme.text)),
        Some(reading) => (
            reading.short.clone(),
            reading.alert.unwrap_or(theme.text_dim),
        ),
        None => ("—".to_owned(), theme.text_faint),
    };
    ui.painter().text(
        Pos2::new(icon.right() + 2.0, area.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(11.0),
        color,
    );
    cell.on_hover_text(spoken)
}

impl HeftApp {
    pub(super) fn show_host_list(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.horizontal(|ui| {
            let title = RichText::new(tr!(hosts)).size(10.5).strong();
            ui.label(title.color(theme.text_dim));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let id = ui.scope_id().with("rail_add_ssh_btn");
                let hint = tr!(add_ssh_host);
                if icon_button(ui, id, IconKind::Plus, 20.0, false, hint, theme).clicked() {
                    self.add_ssh.open = true;
                }
            });
        });
        ui.add_space(4.0);

        let mut order = self.hosts_order.clone();
        order.sort_by_key(|id| self.settings.host_group(id));
        let mut choice = None;
        egui::ScrollArea::vertical()
            .id_salt("sidebar_hosts_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut previous_group = None;
                for id in &order {
                    let Some(host) = self.hosts.get(id) else {
                        continue;
                    };
                    let group = self.settings.host_group(id);
                    if group != previous_group
                        && let Some(label) = group
                    {
                        group_heading(ui, label, theme);
                    }
                    previous_group = group;
                    ui.push_id(id.as_str(), |ui| {
                        self.host_row(ui, id, host, &mut choice, theme);
                        if self.expanded_hosts.contains(id) {
                            self.host_readings(ui, id, host, &mut choice, theme);
                        }
                    });
                }
            });
        if let Some(choice) = choice {
            self.answer_host_list(choice);
        }
    }

    fn answer_host_list(&mut self, choice: Choice) {
        match choice {
            Choice::Toggle(id) => self.toggle_host(id),
            Choice::Open(id, tab) => self.navigate_host_resource(id, tab),
            Choice::Meters(meters) => {
                self.settings.menu_bar = meters;
                self.persist_settings();
            }
            Choice::Readings(hosts, shown) => {
                let choices = hosts.into_iter().map(|id| (id, shown.clone()));
                self.settings.sidebar_readings.extend(choices);
                self.persist_settings();
            }
            Choice::HostSettings => {
                self.settings_editor.section = SettingsSection::Hosts;
                self.enter_resource_tab(ResourceTab::Settings);
            }
        }
    }

    fn toggle_host(&mut self, id: HostId) {
        if self.expanded_hosts.remove(&id) {
            return;
        }
        self.expanded_hosts.insert(id.clone());
        let is_new =
            |host: &HostRuntimeState| host.profile.is_remote() && host.telemetry_history.is_empty();
        if self.hosts.get(&id).is_some_and(is_new) {
            self.ensure_remote_agent_if_needed(&id);
            self.request_telemetry(&id, TelemetryDetail::Summary);
        }
    }

    fn host_row(
        &self,
        ui: &mut Ui,
        id: &HostId,
        host: &HostRuntimeState,
        choice: &mut Option<Choice>,
        theme: &Theme,
    ) {
        let name = &host.profile.label;
        let is_active = *id == self.pane.host_id;
        let row = selectable_row(ui, HOST_HEIGHT, false, theme);
        row.widget_info(|| button_info(true, is_active, name));
        let area = row.rect;
        let middle = |x: f32| Pos2::new(x, area.center().y);
        let painter = ui.painter();
        let (chevron, icon) = (area.left() + 9.5, area.left() + 25.5);
        let chevron = Rect::from_center_size(middle(chevron), Vec2::splat(11.0));
        let icon = Rect::from_center_size(middle(icon), Vec2::splat(13.0));
        let kind = if self.expanded_hosts.contains(id) {
            IconKind::ChevronDown
        } else {
            IconKind::ChevronRight
        };
        paint_icon(painter, chevron, kind, theme.text_dim, 1.4);
        let kind = if host.profile.is_remote() {
            IconKind::HostRemote
        } else {
            IconKind::HostLocal
        };
        let (icon_color, name_color) = if is_active {
            (theme.accent, theme.text)
        } else {
            (theme.text_dim, theme.text_dim)
        };
        paint_icon(painter, icon, kind, icon_color, 1.45);
        if host.profile.is_remote()
            && let Some(color) = agent_color(&host.agent_status, theme)
        {
            painter.circle_filled(middle(area.right() - 8.0), 3.2, color);
        }

        let options = middle(area.right() - 16.0 - OPTIONS_SIZE / 2.0);
        let options = Rect::from_center_size(options, Vec2::splat(OPTIONS_SIZE));
        let start = icon.right() + 6.0;
        let font = FontId::proportional(12.5);
        let short = truncate_text(painter, name, &font, options.left() - start - 2.0);
        if short != *name {
            row.clone().on_hover_text(name);
        }
        painter.text(middle(start), Align2::LEFT_CENTER, short, font, name_color);

        if row.clicked() {
            let pointer = row.interact_pointer_pos();
            let on_chevron = pointer.is_some_and(|pos| pos.x < icon.left());
            *choice = Some(if on_chevron {
                Choice::Toggle(id.clone())
            } else {
                Choice::Open(id.clone(), ResourceTab::HostDashboard)
            });
        }

        let mut corner = ui.new_child(UiBuilder::new().max_rect(options));
        let button = corner.scope_id().with(("host_options", id.as_str()));
        let hint = format!(tr!(sidebar_choose_fmt), name);
        let kind = IconKind::More;
        let button = icon_button(&mut corner, button, kind, OPTIONS_SIZE, false, &hint, theme);
        for popup in [Popup::menu(&button), Popup::context_menu(&row)] {
            popup
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| self.reading_choices(ui, id, host, choice, theme));
        }
    }

    fn reading_choices(
        &self,
        ui: &mut Ui,
        id: &HostId,
        host: &HostRuntimeState,
        choice: &mut Option<Choice>,
        theme: &Theme,
    ) {
        let title = format!(tr!(sidebar_choose_fmt), host.profile.label);
        ui.set_max_width(OPTIONS_WIDTH);
        ui.label(RichText::new(title).size(11.0).color(theme.text_dim));
        let mut shown = self.settings.shown_readings(id);
        for panel in Panel::ALL {
            let reading = self.reading(id, host, panel, theme);
            if panel.resource().is_none() && reading.is_none() {
                continue;
            }
            let label = match reading {
                Some(reading) => format!(tr!(popup_metric_fmt), panel.label(), reading.full),
                None => panel.label().to_owned(),
            };
            let mut on = shown.contains(&panel);
            if ui.checkbox(&mut on, label).changed() {
                if on {
                    shown.insert(panel);
                } else {
                    shown.remove(&panel);
                }
                *choice = Some(Choice::Readings(vec![id.clone()], shown.clone()));
            }
        }
        ui.vertical(|ui| dim_note(ui, tr!(sidebar_hidden_note), theme));
        ui.separator();
        if ui.button(tr!(sidebar_use_for_all)).clicked() {
            *choice = Some(Choice::Readings(self.hosts_order.clone(), shown));
            ui.close();
        }
        if ui.button(tr!(hosts_ssh)).clicked() {
            *choice = Some(Choice::HostSettings);
            ui.close();
        }
    }

    fn host_readings(
        &self,
        ui: &mut Ui,
        id: &HostId,
        host: &HostRuntimeState,
        choice: &mut Option<Choice>,
        theme: &Theme,
    ) {
        let shown = self.settings.shown_readings(id);
        let readings = Panel::ALL.map(|panel| (panel, self.reading(id, host, panel, theme)));
        let (chosen, hidden): (Vec<_>, Vec<_>) = readings
            .into_iter()
            .filter(|(panel, reading)| panel.resource().is_some() || reading.is_some())
            .partition(|(panel, _)| shown.contains(panel));
        let is_urgent = |reading: &Option<Reading>| reading.as_ref().is_some_and(|r| r.is_urgent);
        let urgent = hidden.into_iter().filter(|(_, reading)| is_urgent(reading));
        let cells: Vec<_> = chosen.into_iter().chain(urgent).collect();
        let gaps = READING_GAP * (READINGS_IN_LINE - 1) as f32;
        let width = (ui.available_width() - gaps - NETWORK_WIDTH) / (READINGS_IN_LINE - 1) as f32;
        let menu_bar = self.attach_menu_bar.map(|_| &self.settings.menu_bar);
        for line in cells.chunks(READINGS_IN_LINE) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = READING_GAP;
                for (panel, reading) in line {
                    let tab = ResourceTab::from(*panel);
                    let width = match panel {
                        Panel::Of(Resource::Network) => NETWORK_WIDTH,
                        _ => width,
                    };
                    let active = *id == self.pane.host_id && self.pane.resource_tab == tab;
                    let cell = reading_cell(ui, *panel, reading.as_ref(), width, active, theme);
                    if cell.clicked() {
                        *choice = Some(Choice::Open(id.clone(), tab));
                    }
                    let edited = panel
                        .resource()
                        .and_then(|resource| meter_menu(&cell, menu_bar, id, resource, theme));
                    if let Some(meters) = edited {
                        *choice = Some(Choice::Meters(meters));
                    }
                }
            });
        }
    }

    fn reading(
        &self,
        id: &HostId,
        host: &HostRuntimeState,
        panel: Panel,
        theme: &Theme,
    ) -> Option<Reading> {
        let latest = host.telemetry_history.latest();
        let limits = &self.settings;
        match panel {
            Panel::Of(Resource::Disk) => {
                let folder = self.browsed_folder(id);
                let path = if folder.starts_with('~') {
                    "/"
                } else {
                    &folder
                };
                let volume = latest.and_then(|sample| sample.volume_for_path(path));
                let Some(volume) = volume else {
                    let scanned = host.scan.tree()?.total_bytes();
                    return Some(Reading::new(short_bytes(scanned), format_bytes(scanned)));
                };
                let used = volume.used_pct();
                Some(Reading {
                    alert: disk_alert(used, theme),
                    is_urgent: used >= DISK_FULL_PCT,
                    ..Reading::percent(used)
                })
            }
            Panel::Of(Resource::Cpu) => {
                let (used, limit) = (latest?.cpu.total_pct, limits.cpu_alert_threshold_pct);
                Some(Reading::limited(used, BUSY_CPU_PCT, limit, theme))
            }
            Panel::Of(Resource::Memory) => {
                let (used, limit) = (latest?.memory.used_pct(), limits.mem_alert_threshold_pct);
                Some(Reading::limited(used, BUSY_MEMORY_PCT, limit, theme))
            }
            Panel::Of(Resource::Network) => {
                let rate = latest?.network?.per_sec();
                let full = Resource::Network.unit().format(rate);
                Some(Reading::new(short_bytes(rate), full))
            }
            Panel::Gpu => {
                let hardware = &latest?.hardware;
                let asleep = || Reading::new(tr!(meter_waiting).into(), tr!(no_readings).into());
                let used = hardware.gpu_pct.map(Reading::percent);
                let reported = panel.is_reported_by(hardware);
                reported.then(|| used.unwrap_or_else(asleep))
            }
            Panel::Battery => {
                let hardware = &latest?.hardware;
                let is_low = low_battery(hardware, limits.battery_alert_threshold_pct);
                Some(Reading {
                    alert: is_low.then_some(theme.warn),
                    is_urgent: is_low,
                    ..Reading::percent(f32::from(hardware.battery_pct?))
                })
            }
        }
    }
}

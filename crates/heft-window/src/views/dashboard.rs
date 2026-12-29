use super::overview::{OverviewAction, OverviewInput, host_badges, host_icon};
use super::readings::{self, Range, Series, Timeline, bar_of, facts_of, show_bar, timeline_of};
use crate::state::{HostRuntimeState, PaneState, ResourceTab};
use egui::{Align, Align2, CursorIcon, FontId, Layout, Pos2, Rect, RichText, Sense, Ui, Vec2};
use heft_core::format::{format_bytes, format_pct};
use heft_core::resources::{
    DiskVolumeInfo, ProcessInfo, TelemetryHistory, TelemetrySnapshot, heaviest_apps,
};
use heft_core::{HostId, Resource};
use heft_ui::meters::{MenuBarSettings, Panel, host_meters_button};
use heft_ui::readings::{
    Fact, battery_facts, disk_alert, gpu_facts, gpu_headline, low_battery, resource_color,
    resource_icon, show_facts,
};
use heft_ui::{
    IconKind, PillStyle, Theme, card, card_title_font, cr, icon_pill_button, page_header,
    paint_icon, pill_button, semibold, tr, truncate_text,
};

const NARROWEST_CARD: f32 = 230.0;
pub(super) const CARD_GAP: f32 = 10.0;
const CHART_HEIGHT: f32 = 58.0;
const SHOWN_APPS: usize = 5;
const APP_ROW_HEIGHT: f32 = 20.0;
const OLDEST_PROCESSES_MS: i64 = 60_000;
const SHOWN_VOLUMES: usize = 3;

struct Dashboard<'a> {
    host: &'a HostRuntimeState,
    range: Range,
    theme: &'a Theme,
}

pub fn render_dashboard(
    ui: &mut Ui,
    input: &OverviewInput<'_>,
    menu_bar: Option<&mut MenuBarSettings>,
    pane: &mut PaneState,
    theme: &Theme,
) -> OverviewAction {
    let host_id = input.active_host_id;
    let Some(host) = input.hosts.get(host_id) else {
        return OverviewAction::None;
    };
    let mut action = OverviewAction::None;
    page_header(ui, host_icon(host), &host.profile.label, theme, |ui| {
        host_badges(ui, host, input.snapshots, theme);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            action = page_buttons(ui, host_id, menu_bar, theme);
        });
    });
    egui::ScrollArea::vertical()
        .id_salt(("host_dashboard", host_id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let Some(sample) = host.telemetry_history.latest() else {
                if readings::waiting_for_readings(ui, host, theme) {
                    action = OverviewAction::PollHost(host_id.clone());
                }
                return;
            };
            let range = ui
                .horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        Range::choose(ui, &host.telemetry_history, theme)
                    })
                    .inner
                })
                .inner;
            let page = Dashboard { host, range, theme };
            page.show(ui, sample, input, pane, &mut action);
        });
    action
}

fn page_buttons(
    ui: &mut Ui,
    host_id: &HostId,
    menu_bar: Option<&mut MenuBarSettings>,
    theme: &Theme,
) -> OverviewAction {
    let mut action = OverviewAction::None;
    let id = ui.scope_id();
    let mut button = |ui: &mut Ui, icon, label, style, chosen| {
        if icon_pill_button(ui, id.with(label), icon, label, false, style, theme).clicked() {
            action = chosen;
        }
    };
    let save = OverviewAction::OpenSaveSnapshotModal;
    let (icon, style) = (IconKind::Snapshot, PillStyle::Primary);
    button(ui, icon, tr!(snapshot), style, save);
    let poll = OverviewAction::PollHost(host_id.clone());
    let (icon, style) = (IconKind::Refresh, PillStyle::Subtle);
    button(ui, icon, tr!(refresh), style, poll);
    if let Some(meters) = menu_bar
        && meters.enabled
        && host_meters_button(ui, meters, host_id, theme)
    {
        action = OverviewAction::MetersChanged;
    }
    action
}

pub(super) fn even_cards(
    ui: &mut Ui,
    row: &str,
    count: usize,
    narrowest: f32,
    theme: &Theme,
    mut show: impl FnMut(&mut Ui, usize),
) {
    let fit = ((ui.available_width() + CARD_GAP) / (narrowest + CARD_GAP)) as usize;
    let per_row = match (count, fit) {
        (_, 0 | 1) => 1,
        (4, 2 | 3) => 2,
        _ => fit.min(count),
    };
    let spacing = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, CARD_GAP);
    let key = ui.scope_id().with(("card_heights", row, per_row));
    let mut heights: Vec<f32> = ui.data(|data| data.get_temp(key)).unwrap_or_default();
    heights.resize(count, 0.0);
    let before = heights.clone();
    for first in (0..count).step_by(per_row) {
        let shown = first..(first + per_row).min(count);
        let tallest = before[shown.clone()].iter().copied().fold(0.0, f32::max);
        ui.columns(per_row, |columns| {
            for (index, ui) in shown.zip(columns) {
                card(ui, theme, |ui| {
                    ui.set_min_width(ui.available_width());
                    let contents = ui.scope(|ui| show(ui, index));
                    let used = contents.response.rect.height();
                    ui.add_space((tallest - used).max(0.0));
                    heights[index] = used;
                });
            }
        });
        ui.add_space(CARD_GAP - ui.spacing().item_spacing.y);
    }
    ui.spacing_mut().item_spacing.x = spacing;
    if heights != before {
        ui.data_mut(|data| data.insert_temp(key, heights));
        ui.ctx().request_repaint();
    }
}

struct Heading<'a> {
    icon: IconKind,
    title: &'a str,
    value: String,
    alert: Option<egui::Color32>,
    opens: bool,
}

fn heading(ui: &mut Ui, shown: &Heading<'_>, theme: &Theme) -> bool {
    let size = Vec2::new(ui.available_width(), 20.0);
    let sense = if shown.opens {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (area, response) = ui.allocate_exact_size(size, sense);
    let lit = shown.opens && (response.hovered() || response.has_focus());
    let painter = ui.painter();
    let icon = Rect::from_center_size(
        Pos2::new(area.left() + 7.0, area.center().y),
        Vec2::splat(14.0),
    );
    paint_icon(painter, icon, shown.icon, theme.accent, 1.45);
    let value_color = shown.alert.unwrap_or(theme.text);
    let value = painter.text(
        area.right_center(),
        Align2::RIGHT_CENTER,
        &shown.value,
        card_title_font(),
        value_color,
    );
    let font = card_title_font();
    let start = icon.right() + 7.0;
    let title = truncate_text(painter, shown.title, &font, value.left() - start - 8.0);
    let color = if lit { theme.accent } else { theme.text };
    let place = Pos2::new(start, area.center().y);
    painter.text(place, Align2::LEFT_CENTER, title, font, color);
    if !shown.opens {
        return false;
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Button,
            true,
            format!("{} {}", shown.title, shown.value),
        )
    });
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!(tr!(dashboard_open_fmt), shown.title))
        .clicked()
}

fn recent_processes(history: &TelemetryHistory) -> &[ProcessInfo] {
    let newest = history.latest().map_or(0, |sample| sample.timestamp_ms);
    history
        .iter()
        .rev()
        .take_while(|sample| newest - sample.timestamp_ms <= OLDEST_PROCESSES_MS)
        .find(|sample| !sample.processes.is_empty())
        .map_or(&[], |sample| &sample.processes)
}

fn app_row(ui: &mut Ui, name: &str, value: &str, hint: &str, theme: &Theme) -> bool {
    let size = Vec2::new(ui.available_width(), APP_ROW_HEIGHT);
    let (area, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{name} {value}"))
    });
    let painter = ui.painter();
    if response.hovered() || response.has_focus() {
        let lit = area.expand2(Vec2::new(5.0, 0.0));
        painter.rect_filled(lit, cr(5.0), theme.surface_hi);
    }
    let taken = painter.text(
        area.right_center(),
        Align2::RIGHT_CENTER,
        value,
        FontId::new(11.5, semibold()),
        theme.text,
    );
    let font = FontId::proportional(12.0);
    let name = truncate_text(painter, name, &font, taken.left() - area.left() - 10.0);
    painter.text(
        area.left_center(),
        Align2::LEFT_CENTER,
        name,
        font,
        theme.text,
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint)
        .clicked()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extra {
    Gpu,
    Battery,
    System,
    Views,
}

impl Extra {
    fn panel(self) -> Option<Panel> {
        match self {
            Self::Gpu => Some(Panel::Gpu),
            Self::Battery => Some(Panel::Battery),
            Self::System | Self::Views => None,
        }
    }
}

impl Dashboard<'_> {
    fn show(
        &self,
        ui: &mut Ui,
        sample: &TelemetrySnapshot,
        input: &OverviewInput<'_>,
        pane: &mut PaneState,
        action: &mut OverviewAction,
    ) {
        let theme = self.theme;
        even_cards(
            ui,
            "resources",
            Resource::ALL.len(),
            NARROWEST_CARD,
            theme,
            |ui, index| {
                self.resource(ui, Resource::ALL[index], sample, action);
            },
        );
        let hardware = &sample.hardware;
        let extras: Vec<Extra> = [
            Panel::Gpu.is_reported_by(hardware).then_some(Extra::Gpu),
            Panel::Battery
                .is_reported_by(hardware)
                .then_some(Extra::Battery),
            Some(Extra::System),
            (!input.lens_cfg.views.is_empty()).then_some(Extra::Views),
        ]
        .into_iter()
        .flatten()
        .collect();
        even_cards(
            ui,
            "machine",
            extras.len(),
            NARROWEST_CARD,
            theme,
            |ui, index| {
                let extra = extras[index];
                match extra {
                    Extra::Gpu => self.gpu(ui, sample),
                    Extra::Battery => self.battery(ui, sample),
                    Extra::System => {
                        let title = Heading {
                            icon: IconKind::HostLocal,
                            title: tr!(dashboard_machine),
                            value: String::new(),
                            alert: None,
                            opens: false,
                        };
                        heading(ui, &title, theme);
                        ui.add_space(4.0);
                        show_facts(ui, &readings::system(sample), theme);
                    }
                    Extra::Views => self.views(ui, input, action),
                }
                if pane.scroll_to_device
                    && extra.panel().is_some()
                    && extra.panel() == pane.shown_device
                {
                    ui.scroll_to_rect(ui.min_rect(), Some(Align::Center));
                    let is_moved = |i: &egui::InputState| {
                        i.pointer.any_down() || i.smooth_scroll_delta != Vec2::ZERO
                    };
                    let is_complete = !sample.processes.is_empty();
                    pane.scroll_to_device = !is_complete && !ui.input(is_moved);
                }
            },
        );
    }

    fn open(&self, resource: Resource) -> OverviewAction {
        OverviewAction::JumpTo {
            host_id: self.host.profile.id.clone(),
            tab: ResourceTab::from(resource),
        }
    }

    fn resource(
        &self,
        ui: &mut Ui,
        resource: Resource,
        sample: &TelemetrySnapshot,
        action: &mut OverviewAction,
    ) {
        let theme = self.theme;
        let history = &self.host.telemetry_history;
        let volumes = sample.distinct_volumes(self.main_path());
        let main = sample.volume_for_path(self.main_path());
        let (value, alert) = match resource {
            Resource::Cpu => (format_pct(sample.cpu.total_pct), None),
            Resource::Memory => (format_pct(sample.memory.used_pct()), None),
            Resource::Network => {
                let now = sample
                    .network
                    .map(|now| resource.unit().format(now.per_sec()));
                (now.unwrap_or_else(|| "—".into()), None)
            }
            Resource::Disk => {
                let free = main.map(|volume| {
                    format!(
                        tr!(free_space_fmt),
                        bytes = format_bytes(volume.available_bytes)
                    )
                });
                let alert = main.and_then(|volume| disk_alert(volume.used_pct(), theme));
                (free.unwrap_or_else(|| "—".into()), alert)
            }
        };
        let title = Heading {
            icon: resource_icon(resource),
            title: resource.label(),
            value,
            alert,
            opens: true,
        };
        if heading(ui, &title, theme) {
            *action = self.open(resource);
        }
        ui.add_space(2.0);
        show_bar(ui, &bar_of(resource, sample, main, theme), theme);
        ui.add_space(2.0);
        let chart = timeline_of(resource, theme);
        if chart.show(ui, CHART_HEIGHT, history, self.range, theme) {
            *action = self.open(resource);
        }
        ui.add_space(4.0);
        let mut facts = facts_of(resource, history, sample, theme);
        if resource == Resource::Disk {
            facts.splice(0..0, self.storage(main, &volumes));
        }
        show_facts(ui, &facts, theme);
        if resource == Resource::Disk && self.host.scan.live_disk().is_none() {
            ui.add_space(4.0);
            self.offer_scan(ui, action);
        }
        self.apps(ui, resource, action);
    }

    fn main_path(&self) -> &str {
        let scanned = self.host.scan.live_disk();
        scanned.map_or("/", |tree| tree.root_path.as_str())
    }

    fn storage(&self, main: Option<&DiskVolumeInfo>, volumes: &[&DiskVolumeInfo]) -> Vec<Fact> {
        let mut facts = Vec::new();
        facts.extend(main.map(|volume| {
            let value = format!(
                tr!(popup_of_fmt),
                format_bytes(volume.occupied_bytes()),
                format_bytes(volume.total_bytes)
            );
            Fact::new(tr!(popup_used), value)
        }));
        let reclaimable: u64 = self.host.scan.cleanables().iter().map(|c| c.bytes).sum();
        if reclaimable > 0 {
            let label = tr!(dashboard_reclaimable);
            facts.push(Fact::new(label, format_bytes(reclaimable)).alert_if(true));
        }
        let others = &volumes[usize::from(main.is_some())..];
        facts.extend(others.iter().take(SHOWN_VOLUMES).map(|volume| {
            let free = format_bytes(volume.available_bytes);
            let value = format!(tr!(free_space_fmt), bytes = free);
            Fact::new(volume.mount_point.as_str(), value)
        }));
        if others.len() > SHOWN_VOLUMES {
            let rest = (others.len() - SHOWN_VOLUMES).to_string();
            facts.push(Fact::new(tr!(dashboard_more_volumes), rest));
        }
        facts
    }

    fn offer_scan(&self, ui: &mut Ui, action: &mut OverviewAction) {
        let path = self.host.profile.default_scan_path();
        let id = ui.scope_id().with("dashboard_scan");
        let (label, style) = (tr!(scan_default_path), PillStyle::Subtle);
        let button = pill_button(ui, id, label, false, style, self.theme);
        if button
            .on_hover_text(format!(tr!(scan_scope_fmt), path))
            .clicked()
        {
            *action = OverviewAction::StartScan {
                host_id: self.host.profile.id.clone(),
                path,
            };
        }
    }

    fn apps(&self, ui: &mut Ui, resource: Resource, action: &mut OverviewAction) {
        let processes = recent_processes(&self.host.telemetry_history);
        let heaviest = heaviest_apps(processes, resource, SHOWN_APPS);
        if heaviest.is_empty() {
            return;
        }
        let theme = self.theme;
        ui.add_space(4.0);
        ui.separator();
        let title = match resource {
            Resource::Disk => tr!(dashboard_disk_apps),
            _ => tr!(popup_top_apps),
        };
        let title = RichText::new(title).size(11.0).strong();
        ui.label(title.color(theme.text_faint));
        ui.spacing_mut().item_spacing.y = 0.0;
        for (name, amount) in heaviest {
            let (value, hint) = match resource {
                Resource::Disk => (Resource::Network.unit().format(amount), tr!(popup_open_cpu)),
                _ => (resource.unit().format(amount), tr!(dashboard_open_app)),
            };
            if app_row(ui, name, &value, hint, theme) {
                *action = OverviewAction::FindApp {
                    host_id: self.host.profile.id.clone(),
                    resource: match resource {
                        Resource::Disk => Resource::Cpu,
                        _ => resource,
                    },
                    name: name.to_owned(),
                };
            }
        }
    }

    fn device(&self, ui: &mut Ui, title: &Heading<'_>, series: Series, facts: &[Fact]) {
        heading(ui, title, self.theme);
        ui.add_space(4.0);
        let history = &self.host.telemetry_history;
        let chart = Timeline::percent(series);
        chart.show(ui, CHART_HEIGHT, history, self.range, self.theme);
        ui.add_space(4.0);
        show_facts(ui, facts, self.theme);
    }

    fn gpu(&self, ui: &mut Ui, sample: &TelemetrySnapshot) {
        let title = Heading {
            icon: Panel::Gpu.icon(),
            title: Panel::Gpu.label(),
            value: gpu_headline(&sample.hardware),
            alert: None,
            opens: false,
        };
        let facts = gpu_facts(sample);
        if sample.hardware.gpu_pct.is_none() {
            heading(ui, &title, self.theme);
            ui.add_space(4.0);
            return show_facts(ui, &facts, self.theme);
        }
        let series = Series {
            color: resource_color(Resource::Memory, self.theme),
            live: |sample| sample.hardware.gpu_pct,
            minute: |minute| minute.gpu,
        };
        self.device(ui, &title, series, &facts);
    }

    fn battery(&self, ui: &mut Ui, sample: &TelemetrySnapshot) {
        let level = sample.hardware.battery_pct;
        let title = Heading {
            icon: Panel::Battery.icon(),
            title: level.map_or(tr!(dashboard_devices), |_| Panel::Battery.label()),
            value: level.map_or_else(String::new, |level| {
                format!(tr!(activity_whole_pct_fmt), level)
            }),
            alert: low_battery(&sample.hardware).then_some(self.theme.warn),
            opens: false,
        };
        let facts = battery_facts(sample);
        if level.is_none() {
            heading(ui, &title, self.theme);
            ui.add_space(4.0);
            return show_facts(ui, &facts, self.theme);
        }
        let series = Series {
            color: self.theme.ok,
            live: |sample| sample.hardware.battery_pct.map(f32::from),
            minute: |minute| minute.battery,
        };
        self.device(ui, &title, series, &facts);
    }

    fn views(&self, ui: &mut Ui, input: &OverviewInput<'_>, action: &mut OverviewAction) {
        let title = Heading {
            icon: IconKind::Lenses,
            title: tr!(saved_views),
            value: String::new(),
            alert: None,
            opens: false,
        };
        heading(ui, &title, self.theme);
        ui.add_space(4.0);
        super::overview::saved_views(ui, input.lens_cfg, action, self.theme);
    }
}

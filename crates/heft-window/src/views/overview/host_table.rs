use super::{Fleet, OverviewAction, connection, host_icon};
use crate::host_reading::{Reading, usual_shares};
use crate::state::{HostRuntimeState, ResourceTab};
use crate::views::agents::agent_note;
use egui::{
    Align, Align2, Color32, FontId, Label, Layout, Pos2, Rect, Response, RichText, Stroke, Ui, Vec2,
};
use heft_core::Resource;
use heft_core::format::format_bytes;
use heft_core::resources::{TelemetryHistory, TelemetrySnapshot};
use heft_ui::meters::Panel;
use heft_ui::readings::{power_state, resource_color};
use heft_ui::{
    HistorySeries, PillStyle, Segment, Theme, button_info, card, card_title, paint_icon,
    paint_segmented_bar, paint_sparkline, pill_button, selectable_cell, semibold, tr,
    truncate_text,
};

const ROW_HEIGHT: f32 = 58.0;
const SILENT_ROW_HEIGHT: f32 = 42.0;
const HEADER_HEIGHT: f32 = 20.0;
const GROUP_HEIGHT: f32 = 24.0;
const CELL_PADDING: f32 = 8.0;
const HOST_SHARE: f32 = 1.4;
const CURVE_WIDTH: f32 = 72.0;
const NARROWEST_CURVE: f32 = 28.0;
const CURVE_HEIGHT: f32 = 14.0;
const CURVE_SAMPLES: usize = 60;

fn share_of(panel: Panel) -> f32 {
    match panel {
        Panel::Of(Resource::Cpu) => 1.4,
        _ => 1.1,
    }
}

struct Curve {
    values: Vec<f32>,
    highest: f32,
}

struct Contents {
    note: String,
    hint: String,
    usual: Option<[f32; 2]>,
    curve: Option<Curve>,
}

fn recent(history: &TelemetryHistory, value: fn(&TelemetrySnapshot) -> f32) -> Vec<f32> {
    let skipped = history.len().saturating_sub(CURVE_SAMPLES);
    history.iter().skip(skipped).map(value).collect()
}

fn volumes_text(sample: &TelemetrySnapshot, main_path: &str) -> String {
    let volumes = sample.distinct_volumes(main_path);
    let line = |volume: &&heft_core::resources::DiskVolumeInfo| {
        format!(
            tr!(volume_choice_fmt),
            volume.mount_point,
            format_bytes(volume.available_bytes),
            format_bytes(volume.total_bytes)
        )
    };
    let mut lines: Vec<String> = volumes.iter().map(line).collect();
    if lines.len() > 1 {
        lines.push(tr!(shared_space_note).to_owned());
    }
    lines.join("\n")
}

fn contents(
    panel: Panel,
    host: &HostRuntimeState,
    sample: &TelemetrySnapshot,
    fleet: Fleet<'_>,
) -> Contents {
    let history = &host.telemetry_history;
    let mut shown = Contents {
        note: String::new(),
        hint: String::new(),
        usual: None,
        curve: None,
    };
    match panel {
        Panel::Of(Resource::Disk) => {
            let main = sample.volume_for_path(host.main_path());
            let free = main.map(|volume| {
                let bytes = format_bytes(volume.available_bytes);
                format!(tr!(free_space_fmt), bytes = bytes)
            });
            shown.note = free.unwrap_or_default();
            shown.hint = volumes_text(sample, host.main_path());
        }
        Panel::Of(Resource::Cpu) => {
            let usual = fleet.usual(host);
            shown.usual = usual.and_then(|usual| usual_shares(Resource::Cpu, sample, usual));
            let usual = shown
                .usual
                .map(|[low, high]| format!(tr!(usually_fmt), low * 100.0, high * 100.0));
            shown.note = usual.unwrap_or_default();
            shown.curve = Some(Curve {
                values: recent(history, |sample| sample.cpu.total_pct),
                highest: 100.0,
            });
        }
        Panel::Of(Resource::Memory) => {
            let (used, total) = (sample.memory.used_bytes, sample.memory.total_bytes);
            shown.note = format!(tr!(popup_of_fmt), format_bytes(used), format_bytes(total));
        }
        Panel::Of(Resource::Network) => {
            let rate =
                |sample: &TelemetrySnapshot| sample.network.unwrap_or_default().per_sec() as f32;
            let values = recent(history, rate);
            let highest = values.iter().copied().fold(0.0, f32::max);
            shown.curve = sample.network.map(|_| Curve { values, highest });
            let traffic = sample.network.map(|now| {
                let (down, up) = (now.received_per_sec, now.sent_per_sec);
                let (down, up) = (format_bytes(down), format_bytes(up));
                format!(tr!(network_down_up_fmt), down = down, up = up)
            });
            shown.note = traffic.unwrap_or_default();
        }
        Panel::Battery => {
            let alert_pct = fleet.settings.battery_alert_threshold_pct;
            let state = power_state(&sample.hardware, alert_pct);
            shown.note = state.unwrap_or_default().to_owned();
        }
        Panel::Gpu => {}
    }
    shown
}

fn panel_color(panel: Panel, theme: &Theme) -> Color32 {
    panel
        .resource()
        .map_or(theme.accent, |resource| resource_color(resource, theme))
}

fn paint_reading(
    ui: &Ui,
    cell: Rect,
    reading: &Reading,
    shown: &Contents,
    color: Color32,
    theme: &Theme,
) {
    let painter = ui.painter();
    let area = cell.shrink2(Vec2::new(CELL_PADDING, 0.0));
    let line = |y: f32| Pos2::new(area.left(), area.top() + y);
    let font = FontId::new(13.0, semibold());
    let text = reading.alert.unwrap_or(theme.text);
    let value = painter.text(line(14.0), Align2::LEFT_CENTER, &reading.full, font, text);
    let bar = Rect::from_min_size(line(26.0), Vec2::new(area.width(), 5.0));
    let color = reading.alert.unwrap_or(color);
    if let Some(share) = reading.share {
        paint_segmented_bar(painter, bar, &[Segment { share, color }], theme);
    }
    if let Some(usual) = shown.usual {
        let at = |share: f32| bar.left() + bar.width() * share.clamp(0.0, 1.0);
        let [low, high] = usual.map(at);
        let range = Stroke::new(2.0_f32, theme.text_dim);
        painter.hline(low..=high.max(low + 3.0), bar.bottom() + 3.0, range);
    }
    if let Some(curve) = &shown.curve {
        let place = if reading.share.is_some() {
            let width = (area.right() - value.right() - 10.0).min(CURVE_WIDTH);
            let size = Vec2::new(width, CURVE_HEIGHT);
            Rect::from_min_size(line(6.0) + Vec2::new(area.width() - width, 0.0), size)
        } else {
            bar.expand2(Vec2::new(0.0, 3.0))
        };
        if place.width() >= NARROWEST_CURVE {
            let series = HistorySeries {
                values: &curve.values,
                max_val: curve.highest,
                color,
            };
            paint_sparkline(painter, place, &series);
        }
    }
    let font = FontId::proportional(11.0);
    let note = truncate_text(painter, &shown.note, &font, area.width());
    let color = theme.text_dim;
    painter.text(line(44.0), Align2::LEFT_CENTER, note, font, color);
}

pub(super) fn show(ui: &mut Ui, fleet: Fleet<'_>) -> Option<OverviewAction> {
    let theme = fleet.theme;
    let has_battery = fleet.hosts.iter().any(|host| {
        let latest = host.telemetry_history.latest();
        latest.is_some_and(|sample| sample.hardware.battery_pct.is_some())
    });
    let mut panels: Vec<Panel> = Resource::ALL.map(Panel::Of).into();
    panels.extend(has_battery.then_some(Panel::Battery));
    let mut action = None;
    card(ui, theme, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let shares: f32 = panels.iter().copied().map(share_of).sum();
        let unit = ui.available_width() / (HOST_SHARE + shares);
        fleet.header(ui, &panels, unit);
        let mut previous_group = None;
        for host in fleet.hosts {
            let group = fleet.settings.host_group(&host.profile.id);
            fleet.line(ui);
            if group != previous_group
                && let Some(label) = group
            {
                let size = Vec2::new(ui.available_width(), GROUP_HEIGHT);
                let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let start = area.left_center() + Vec2::new(CELL_PADDING, 0.0);
                let font = FontId::new(11.0, semibold());
                let color = theme.text_dim;
                ui.painter()
                    .text(start, Align2::LEFT_CENTER, label, font, color);
            }
            previous_group = group;
            ui.push_id(host.profile.id.as_str(), |ui| {
                ui.horizontal(|ui| fleet.row(ui, host, &panels, unit, &mut action));
            });
        }
    });
    action
}

impl Fleet<'_> {
    fn line(&self, ui: &Ui) {
        let y = ui.cursor().top();
        let edge = Stroke::new(1.0_f32, self.theme.stroke);
        ui.painter().hline(ui.max_rect().x_range(), y, edge);
    }

    fn header(&self, ui: &mut Ui, panels: &[Panel], unit: f32) {
        card_title(ui, tr!(overview_hosts), self.theme);
        ui.add_space(6.0);
        let size = Vec2::new(ui.available_width(), HEADER_HEIGHT);
        let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let mut left = area.left() + CELL_PADDING + HOST_SHARE * unit;
        for panel in panels {
            let start = Pos2::new(left, area.center().y);
            let (font, color) = (FontId::proportional(11.0), self.theme.text_dim);
            ui.painter()
                .text(start, Align2::LEFT_CENTER, panel.label(), font, color);
            left += share_of(*panel) * unit;
        }
    }

    fn row(
        &self,
        ui: &mut Ui,
        host: &HostRuntimeState,
        panels: &[Panel],
        unit: f32,
        action: &mut Option<OverviewAction>,
    ) {
        let theme = self.theme;
        let latest = host.telemetry_history.latest();
        let height = latest.map_or(SILENT_ROW_HEIGHT, |_| ROW_HEIGHT);
        let mut open = |tab| {
            *action = Some(OverviewAction::JumpTo {
                host_id: host.profile.id.clone(),
                tab,
            });
        };
        if self
            .host_cell(ui, host, Vec2::new(HOST_SHARE * unit, height))
            .clicked()
        {
            open(ResourceTab::HostDashboard);
        }
        let Some(sample) = latest else {
            if let Some(chosen) = self.silent_host(ui, host) {
                *action = Some(chosen);
            }
            return;
        };
        for panel in panels {
            let size = Vec2::new(share_of(*panel) * unit, ROW_HEIGHT);
            let reading = Reading::of(*panel, host, host.main_path(), self.settings, theme);
            let Some(reading) = reading else {
                let opens = panel.resource().is_some();
                let cell = if opens {
                    selectable_cell(ui, size, false, theme)
                } else {
                    ui.allocate_exact_size(size, egui::Sense::hover()).1
                };
                let start = cell.rect.min + Vec2::new(CELL_PADDING, 14.0);
                let font = FontId::proportional(13.0);
                let (none, color) = (tr!(meter_waiting), theme.text_faint);
                ui.painter()
                    .text(start, Align2::LEFT_CENTER, none, font, color);
                let hint = format!(tr!(dashboard_open_fmt), panel.label());
                if opens && cell.on_hover_text(hint).clicked() {
                    open(ResourceTab::from(*panel));
                }
                continue;
            };
            let cell = selectable_cell(ui, size, false, theme);
            let name = format!(tr!(attention_name_fmt), host.profile.label, panel.label());
            let spoken = format!(tr!(popup_metric_fmt), name, reading.full);
            cell.widget_info(|| button_info(true, false, &spoken));
            let shown = contents(*panel, host, sample, *self);
            let color = panel_color(*panel, theme);
            paint_reading(ui, cell.rect, &reading, &shown, color, theme);
            let open_hint = format!(tr!(dashboard_open_fmt), panel.label());
            let lines = [shown.hint, shown.note, open_hint].into_iter();
            let hint: Vec<String> = lines.filter(|line| !line.is_empty()).collect();
            if cell.on_hover_text(hint.join("\n")).clicked() {
                open(ResourceTab::from(*panel));
            }
        }
    }

    fn host_cell(&self, ui: &mut Ui, host: &HostRuntimeState, size: Vec2) -> Response {
        let theme = self.theme;
        let name = &host.profile.label;
        let cell = selectable_cell(ui, size, false, theme);
        cell.widget_info(|| button_info(true, false, name));
        let area = cell.rect.shrink2(Vec2::new(CELL_PADDING, 0.0));
        let painter = ui.painter();
        let icon = Pos2::new(area.left() + 7.0, area.center().y - 8.0);
        let icon = Rect::from_center_size(icon, Vec2::splat(14.0));
        paint_icon(painter, icon, host_icon(host), theme.text_dim, 1.45);
        let start = |y: f32| Pos2::new(icon.right() + 7.0, area.center().y + y);
        let room = area.right() - start(0.0).x;
        let line = |y: f32, text: &str, font: FontId, color| {
            let text = truncate_text(painter, text, &font, room);
            painter.text(start(y), Align2::LEFT_CENTER, text, font, color);
        };
        line(-8.0, name, FontId::new(13.0, semibold()), theme.text);

        let (state, color) = connection(host, theme);
        let system = host.telemetry_history.latest().map(|sample| &sample.host);
        let (note, color) = match system {
            Some(system) if color == theme.ok => (system.os.as_str(), theme.text_dim),
            _ => (state, color),
        };
        line(9.0, note, FontId::proportional(11.0), color);

        let about = system.map(|system| {
            let (os, arch) = (&system.os, &system.arch);
            format!(tr!(host_about_fmt), system.hostname, os, arch)
        });
        let saved = self.snapshots.iter();
        let saved = saved.filter(|meta| meta.host_id == host.profile.id).count();
        let hint: Vec<String> = [
            Some(name.clone()),
            about,
            Some(state.to_owned()),
            agent_note(&host.agent_status).map(str::to_owned),
            host.last_error.clone(),
            (saved > 0).then(|| format!(tr!(snap_fmt), host_snaps = saved)),
        ]
        .into_iter()
        .flatten()
        .collect();
        cell.on_hover_text(hint.join("\n"))
    }

    fn silent_host(&self, ui: &mut Ui, host: &HostRuntimeState) -> Option<OverviewAction> {
        let mut action = None;
        let size = Vec2::new(ui.available_width(), SILENT_ROW_HEIGHT);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = CELL_PADDING;
            ui.add_space(CELL_PADDING);
            let id = ui.scope_id();
            let host_id = host.profile.id.clone();
            let mut button = |label, style, chosen| {
                if pill_button(ui, id.with(label), label, false, style, self.theme).clicked() {
                    action = Some(chosen);
                }
            };
            if host.profile.is_remote() {
                let poll = OverviewAction::PollHost(host_id.clone());
                button(tr!(connect_poll), PillStyle::Subtle, poll);
            }
            let tab = ResourceTab::Disk;
            let open = OverviewAction::JumpTo { host_id, tab };
            button(tab.label(), PillStyle::Ghost, open);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(CELL_PADDING);
                let error = host.last_error.as_deref();
                let text = error.unwrap_or(tr!(no_readings));
                let text = RichText::new(text).size(12.0).color(self.theme.text_dim);
                ui.add(Label::new(text).truncate());
            });
        });
        action
    }
}

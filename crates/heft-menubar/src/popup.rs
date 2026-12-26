use crate::feed::{MachineReadings, MeterPoint};
use crate::{compact_rate, main_volume};
use egui::{self, Align, Align2, FontId, Layout, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use heft_core::Resource;
use heft_core::format::format_bytes;
use heft_core::resources::{DiskVolumeInfo, MemoryPressure, ProcessInfo, TelemetrySnapshot};
use heft_ui::meters::{MeterRule, rule_editor};
use heft_ui::{
    IconKind, PillStyle, Sparkline, Theme, capacity_meter, cr, icon_button, paint_icon,
    paint_sparkline_area, pill_button, tr, truncate_text, with_alpha,
};
use std::collections::HashMap;

pub const POPUP_WIDTH: f32 = 300.0;
pub const POPUP_CORNER: f32 = 12.0;
const TOP_APPS: usize = 8;
const ROW_HEIGHT: f32 = 22.0;
const LONGEST_REASON: usize = 240;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopupAction {
    Open { search: Option<String> },
    Follow(Option<MeterRule>),
    Settings,
    Quit,
}

pub struct PopupInput<'a> {
    pub meter: Resource,
    pub rule: Option<MeterRule>,
    pub machine: Option<&'a str>,
    pub readings: &'a MachineReadings,
}

pub fn render_popup(
    ui: &mut Ui,
    input: &PopupInput<'_>,
    theme: &Theme,
) -> (Option<PopupAction>, f32) {
    let mut action = None;
    let frame = egui::Frame::new()
        .fill(theme.bg_top)
        .stroke(Stroke::new(1.0_f32, theme.stroke))
        .corner_radius(cr(POPUP_CORNER))
        .inner_margin(egui::Margin::same(12));
    let shown = frame.show(ui, |ui| {
        ui.set_width(POPUP_WIDTH - 26.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        let latest = input.readings.latest.as_deref();
        header(ui, input, theme);
        if let Some(error) = &input.readings.error {
            unreachable_details(ui, error, theme);
        } else {
            match input.meter {
                Resource::Cpu => cpu_details(ui, input, latest, theme),
                Resource::Memory => memory_details(ui, input, latest, theme),
                Resource::Disk => disk_details(ui, latest, theme),
                Resource::Network => network_details(ui, input, latest, theme),
            }
            if input.meter != Resource::Disk
                && let Some(app) = top_apps(ui, input.meter, latest, theme)
            {
                action = Some(PopupAction::Open { search: Some(app) });
            }
        }
        ui.separator();
        let title = RichText::new(tr!(meter_show)).size(11.0);
        ui.label(title.color(theme.text_dim));
        if let Some(rule) = rule_editor(ui, input.meter, input.rule, theme) {
            action = Some(PopupAction::Follow(rule));
        }
        ui.separator();
        ui.horizontal(|ui| {
            let id = ui.scope_id();
            let open = id.with("popup_open");
            if pill_button(ui, open, tr!(open_heft), true, PillStyle::Primary, theme).clicked() {
                action = Some(PopupAction::Open { search: None });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let quit = id.with("popup_quit");
                if pill_button(ui, quit, tr!(quit_heft), false, PillStyle::Ghost, theme).clicked() {
                    action = Some(PopupAction::Quit);
                }
                let gear = id.with("popup_settings");
                let kind = IconKind::Settings;
                if icon_button(ui, gear, kind, 24.0, false, tr!(settings), theme).clicked() {
                    action = Some(PopupAction::Settings);
                }
            });
        });
    });
    (action, shown.response.rect.height())
}

fn unreachable_details(ui: &mut Ui, error: &str, theme: &Theme) {
    let title = RichText::new(tr!(popup_unreachable)).size(12.0).strong();
    ui.label(title.color(theme.warn));
    let reason: String = error.chars().take(LONGEST_REASON).collect();
    ui.label(RichText::new(reason).size(11.0).color(theme.text_dim));
}

fn header(ui: &mut Ui, input: &PopupInput<'_>, theme: &Theme) {
    let meter = input.meter;
    let answered = input.readings.error.is_none();
    let latest = input.readings.latest.as_deref().filter(|_| answered);
    let (icon, value) = match meter {
        Resource::Cpu => (IconKind::Cpu, latest.map(|s| s.cpu.total_pct)),
        Resource::Memory => (IconKind::Memory, latest.map(|s| s.memory.used_pct())),
        Resource::Disk => (
            IconKind::Disk,
            latest.and_then(main_volume).map(|v| v.used_pct()),
        ),
        Resource::Network => (IconKind::Network, None),
    };
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
        paint_icon(ui.painter(), rect, icon, theme.accent, 1.5);
        ui.label(
            RichText::new(meter.label())
                .size(15.0)
                .strong()
                .color(theme.text),
        );
        if let Some(machine) = input.machine {
            let room = ui.available_width() - 60.0;
            let name = truncate_text(ui.painter(), machine, &FontId::proportional(12.0), room);
            ui.label(RichText::new(name).size(12.0).color(theme.text_dim));
        }
        if let Some(value) = value {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = format!(tr!(meter_pct_fmt), value);
                ui.label(RichText::new(text).size(20.0).strong().color(theme.text));
            });
        }
    });
}

fn fact(ui: &mut Ui, label: &str, value: &str, theme: &Theme) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(12.0).color(theme.text_dim));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).size(12.0).color(theme.text));
        });
    });
}

fn span_text(readings: &MachineReadings) -> String {
    let at = |point: Option<&MeterPoint>| point.map_or(0, |point| point.at_ms);
    let points = &readings.points;
    let seconds = (at(points.back()) - at(points.front())).max(0) / 1000;
    if seconds < 60 {
        format!(tr!(popup_last_seconds_fmt), seconds)
    } else {
        format!(tr!(popup_last_minutes_fmt), seconds / 60)
    }
}

fn chart(
    ui: &mut Ui,
    input: &PopupInput<'_>,
    title: &str,
    now: &str,
    top: Option<f32>,
    value: impl Fn(&MeterPoint) -> f32,
    theme: &Theme,
) {
    let values: Vec<f32> = input.readings.points.iter().map(value).collect();
    let highest = values.iter().copied().fold(0.0_f32, f32::max);
    let chart = Sparkline {
        values: &values,
        max_val: top.unwrap_or(highest * 1.15),
        line_color: theme.accent,
        title,
        current_label: now,
        scrubbed_idx: None,
        height: 56.0,
    };
    paint_sparkline_area(ui, chart, theme);
}

fn cpu_details(
    ui: &mut Ui,
    input: &PopupInput<'_>,
    latest: Option<&TelemetrySnapshot>,
    theme: &Theme,
) {
    let span = span_text(input.readings);
    chart(ui, input, &span, "", Some(100.0), |p| p.cpu_pct, theme);
    let Some(sample) = latest else {
        return;
    };
    let [one, five, fifteen] = sample.cpu.load_avg;
    let load = format!(tr!(popup_load_fmt), one, five, fifteen);
    fact(ui, tr!(popup_load), &load, theme);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(tr!(popup_cores))
                .size(12.0)
                .color(theme.text_dim),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let cores = &sample.cpu.per_core_pct;
            let room = ui.available_width() - 40.0;
            let step = (room / cores.len().max(1) as f32).min(14.0);
            let size = Vec2::new(step * cores.len() as f32, 22.0);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            for (index, pct) in cores.iter().enumerate() {
                let left = rect.left() + step * index as f32;
                let bar = Rect::from_min_size(
                    Pos2::new(left + 2.0, rect.top()),
                    Vec2::new(step - 2.0, rect.height()),
                );
                let filled = (pct / 100.0).clamp(0.04, 1.0) * bar.height();
                let color = if *pct >= 85.0 {
                    theme.warn
                } else {
                    theme.accent
                };
                ui.painter().rect_filled(bar, cr(2.0), theme.bg_bottom);
                ui.painter()
                    .rect_filled(bar.with_min_y(bar.bottom() - filled), cr(2.0), color);
            }
        });
    });
}

fn memory_details(
    ui: &mut Ui,
    input: &PopupInput<'_>,
    latest: Option<&TelemetrySnapshot>,
    theme: &Theme,
) {
    let span = span_text(input.readings);
    chart(ui, input, &span, "", Some(100.0), |p| p.memory_pct, theme);
    let Some(sample) = latest else {
        return;
    };
    let of = |used, total| format!(tr!(popup_of_fmt), format_bytes(used), format_bytes(total));
    let memory = &sample.memory;
    let used = of(memory.used_bytes, memory.total_bytes);
    fact(ui, tr!(popup_used), &used, theme);
    let swap = of(memory.swap_used, memory.swap_total);
    fact(ui, tr!(popup_swap), &swap, theme);
    if let Some(pressure) = memory.pressure {
        let text = match pressure {
            MemoryPressure::Normal => tr!(popup_pressure_normal),
            MemoryPressure::Warning => tr!(popup_pressure_warning),
            MemoryPressure::Critical => tr!(popup_pressure_critical),
        };
        fact(ui, tr!(popup_pressure), text, theme);
    }
}

fn disk_details(ui: &mut Ui, latest: Option<&TelemetrySnapshot>, theme: &Theme) {
    let Some(sample) = latest else {
        return;
    };
    for volume in distinct_volumes(sample) {
        let (used, total) = (volume.occupied_bytes(), volume.total_bytes);
        capacity_meter(ui, used, total, 0, &volume.name, theme);
    }
}

fn distinct_volumes(sample: &TelemetrySnapshot) -> Vec<&DiskVolumeInfo> {
    let mut distinct: Vec<&DiskVolumeInfo> = Vec::new();
    for volume in main_volume(sample).into_iter().chain(&sample.volumes) {
        let same = |seen: &&DiskVolumeInfo| {
            seen.name == volume.name && seen.total_bytes == volume.total_bytes
        };
        if !distinct.iter().any(same) {
            distinct.push(volume);
        }
    }
    distinct
}

fn network_details(
    ui: &mut Ui,
    input: &PopupInput<'_>,
    latest: Option<&TelemetrySnapshot>,
    theme: &Theme,
) {
    let Some(network) = latest.map(|s| s.network) else {
        return;
    };
    let Some(network) = network else {
        let text = RichText::new(tr!(popup_no_network)).size(12.0);
        ui.label(text.color(theme.text_dim));
        return;
    };
    let down = compact_rate(network.received_per_sec);
    let received = |p: &MeterPoint| p.received_per_sec as f32;
    chart(ui, input, tr!(popup_download), &down, None, received, theme);
    let up = compact_rate(network.sent_per_sec);
    let sent = |p: &MeterPoint| p.sent_per_sec as f32;
    chart(ui, input, tr!(popup_upload), &up, None, sent, theme);
    let received = format_bytes(network.received_bytes);
    fact(ui, tr!(popup_received), &received, theme);
    fact(
        ui,
        tr!(popup_sent),
        &format_bytes(network.sent_bytes),
        theme,
    );
}

fn heaviest(processes: &[ProcessInfo], meter: Resource) -> Vec<(&str, u64)> {
    let mut totals: HashMap<&str, u64> = HashMap::new();
    for process in processes {
        *totals.entry(process.app_name()).or_default() += meter.used_by(process);
    }
    let mut apps: Vec<_> = totals.into_iter().filter(|(_, used)| *used > 0).collect();
    apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    apps.truncate(TOP_APPS);
    apps
}

fn top_apps(
    ui: &mut Ui,
    meter: Resource,
    latest: Option<&TelemetrySnapshot>,
    theme: &Theme,
) -> Option<String> {
    ui.label(
        RichText::new(tr!(popup_top_apps))
            .size(12.0)
            .strong()
            .color(theme.text),
    );
    let apps = heaviest(latest.map_or(&[][..], |s| &s.processes), meter);
    let size = Vec2::new(ui.available_width(), ROW_HEIGHT * TOP_APPS as f32);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let font = FontId::proportional(12.0);
    if apps.is_empty() {
        let read = latest.is_some_and(|sample| !sample.processes.is_empty());
        let text = if read {
            tr!(popup_no_apps)
        } else {
            tr!(popup_reading_apps)
        };
        let painter = ui.painter();
        painter.text(
            area.center(),
            Align2::CENTER_CENTER,
            text,
            font,
            theme.text_dim,
        );
        return None;
    }
    let most = apps[0].1.max(1);
    let mut opened = None;
    for (index, (name, amount)) in apps.into_iter().enumerate() {
        let top = area.top() + ROW_HEIGHT * index as f32;
        let row = Rect::from_min_size(
            Pos2::new(area.left(), top),
            Vec2::new(area.width(), ROW_HEIGHT - 2.0),
        );
        let id = ui.scope_id().with(("popup_app", index));
        let response = ui.interact(row, id, Sense::click());
        let painter = ui.painter();
        let share = amount as f32 / most as f32;
        let bar = row.with_max_x(row.left() + (row.width() * share).max(4.0));
        painter.rect_filled(row, cr(5.0), with_alpha(theme.surface_hi, 0.35));
        painter.rect_filled(bar, cr(5.0), with_alpha(theme.accent, 0.28));
        if response.hovered() {
            let edge = Stroke::new(1.0_f32, theme.accent);
            painter.rect_stroke(row, cr(5.0), edge, egui::StrokeKind::Inside);
        }
        let value = meter.unit().format(amount);
        let right = Pos2::new(row.right() - 7.0, row.center().y);
        let taken = painter.text(right, Align2::RIGHT_CENTER, value, font.clone(), theme.text);
        let room = taken.left() - row.left() - 16.0;
        let label = truncate_text(painter, name, &font, room);
        let left = Pos2::new(row.left() + 7.0, row.center().y);
        painter.text(left, Align2::LEFT_CENTER, label, font.clone(), theme.text);
        let hint = response.on_hover_text(tr!(popup_open_app));
        if hint
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            opened = Some(name.to_owned());
        }
    }
    opened
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_core::resources::{NetworkSnapshot, ProcessTraffic};
    use std::sync::Arc;

    fn volume(name: &str, mount_point: &str) -> DiskVolumeInfo {
        DiskVolumeInfo {
            name: name.into(),
            mount_point: mount_point.into(),
            fs_type: String::new(),
            total_bytes: 100,
            available_bytes: 40,
            used_bytes: 60,
        }
    }

    fn sample() -> TelemetrySnapshot {
        let mut sample = TelemetrySnapshot {
            network: Some(NetworkSnapshot::default()),
            volumes: vec![volume("System", "/")],
            ..Default::default()
        };
        sample.cpu.per_core_pct = vec![20.0; 8];
        sample
    }

    fn process(exe: &str, cpu_pct: f32, memory: u64) -> ProcessInfo {
        ProcessInfo {
            pid: 1,
            name: "helper".into(),
            exe: Some(exe.into()),
            cpu_pct,
            rss_bytes: memory,
            network: Some(ProcessTraffic {
                received_per_sec: memory,
                sent_per_sec: 0,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn helpers_count_toward_their_app() {
        let processes = [
            process("/Applications/Maps.app/Contents/MacOS/Maps", 4.0, 10),
            process("/Applications/Maps.app/Contents/Helpers/helper", 5.0, 10),
            process("/usr/bin/helper", 8.0, 50),
        ];
        assert_eq!(
            heaviest(&processes, Resource::Cpu),
            [("Maps", 900), ("helper", 800)]
        );
        assert_eq!(heaviest(&processes, Resource::Memory)[0], ("helper", 50));
    }

    #[test]
    fn a_disk_seen_through_two_mounts_is_listed_once() {
        let mut sample = sample();
        let mut twin = volume("System", "/twin");
        twin.available_bytes /= 2;
        let other = volume("Backup", "/backup");
        sample.volumes.extend([twin, other]);
        let names: Vec<_> = distinct_volumes(&sample)
            .iter()
            .map(|v| v.mount_point.as_str())
            .collect();
        assert_eq!(names, ["/", "/backup"]);
    }

    fn click_through(meter: Resource, readings: &MachineReadings) -> Vec<PopupAction> {
        let ctx = egui::Context::default();
        let theme = heft_ui::theme_for(heft_ui::ThemeKind::Obsidian);
        let mut found = Vec::new();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, 700.0));
        let frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let mut result = (None, 0.0);
            let mut output = ctx.run_ui(input, |ui| {
                let popup = PopupInput {
                    meter,
                    rule: Some(MeterRule { above: Some(80) }),
                    machine: Some("demo"),
                    readings,
                };
                result = render_popup(ui, &popup, &theme);
            });
            output.textures_delta.clear();
            result
        };
        let (_, height) = frame(Vec::new());
        assert!(height > 60.0 && height < 700.0);
        for y in (0..height as usize).step_by(8) {
            for x in [40.0, 80.0, 215.0, 260.0] {
                let pos = Pos2::new(x, y as f32);
                for pressed in [true, false] {
                    let (action, _) = frame(vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]);
                    if let Some(action) = action
                        && !found.contains(&action)
                    {
                        found.push(action);
                    }
                }
            }
        }
        found
    }

    #[test]
    fn every_popup_opens_heft_settings_and_quits() {
        let mut sample = sample();
        sample.processes = vec![process(
            "/Applications/Maps.app/Contents/MacOS/Maps",
            4.0,
            10,
        )];
        let readings = MachineReadings {
            points: [MeterPoint::default(); 3].into(),
            latest: Some(Arc::new(sample)),
            ..Default::default()
        };
        for meter in Resource::ALL {
            let found = click_through(meter, &readings);
            for action in [
                PopupAction::Open { search: None },
                PopupAction::Follow(None),
                PopupAction::Follow(Some(MeterRule::default())),
                PopupAction::Settings,
                PopupAction::Quit,
            ] {
                assert!(found.contains(&action), "{meter:?} {action:?}");
            }
            let app = PopupAction::Open {
                search: Some("Maps".into()),
            };
            let lists_apps = meter != Resource::Disk;
            assert_eq!(found.contains(&app), lists_apps);
        }
    }
    #[test]
    fn an_unreachable_machine_shows_no_old_apps() {
        let mut sample = sample();
        sample.processes = vec![process("/usr/bin/helper", 4.0, 10)];
        let readings = MachineReadings {
            latest: Some(Arc::new(sample)),
            error: Some("offline".into()),
            ..Default::default()
        };
        let found = click_through(Resource::Cpu, &readings);
        let searches =
            |action: &PopupAction| matches!(action, PopupAction::Open { search: Some(_) });
        assert!(!found.iter().any(searches));
        assert!(found.contains(&PopupAction::Settings));
    }
}

mod cpu;
mod disk;
mod memory;
mod network;
mod parts;
mod processes;

use crate::feed::MachineReadings;
use egui::style::ScrollStyle;
use egui::{
    self, Align, Align2, FontId, Layout, Rect, RichText, ScrollArea, Sense, Stroke, Ui, Vec2,
};
use heft_core::Resource;
use heft_ui::meters::{MeterRule, rule_editor};
use heft_ui::{
    IconKind, PillStyle, Theme, cr, icon_button, paint_icon, pill_button, semibold, tr,
    truncate_text,
};

pub const POPUP_WIDTH: f32 = 300.0;
pub const POPUP_CORNER: f32 = 12.0;
const LONGEST_REASON: usize = 240;
const EDGE: f32 = 13.0;
const HEADER_HEIGHT: f32 = 24.0;
const FOOTER_HEIGHT: f32 = 106.0;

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
    pub room: f32,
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
        ui.set_width(POPUP_WIDTH - EDGE * 2.0);
        ui.set_max_height(input.room - EDGE * 2.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        if header(ui, input, theme) {
            action = Some(PopupAction::Settings);
        }
        ui.spacing_mut().scroll = ScrollStyle::thin();
        ScrollArea::vertical()
            .id_salt(input.meter)
            .auto_shrink([false, true])
            .max_height(ui.available_height() - FOOTER_HEIGHT)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                if let Some(app) = readings(ui, input, theme) {
                    action = Some(PopupAction::Open { search: Some(app) });
                }
            });
        if let Some(chosen) = footer(ui, input, theme) {
            action = Some(chosen);
        }
    });
    (action, shown.response.rect.height())
}

fn readings(ui: &mut Ui, input: &PopupInput<'_>, theme: &Theme) -> Option<String> {
    let readings = input.readings;
    if let Some(error) = &readings.error {
        unreachable_details(ui, error, theme);
        return None;
    }
    let latest = readings.latest.as_deref();
    if let Some(sample) = latest {
        match input.meter {
            Resource::Cpu => cpu::cpu_details(ui, readings, sample, theme),
            Resource::Memory => memory::memory_details(ui, readings, sample, theme),
            Resource::Disk => disk::disk_details(ui, readings, sample, theme),
            Resource::Network => network::network_details(ui, readings, sample, theme),
        }
    }
    processes::top_processes(ui, input.meter, latest, theme)
}

fn unreachable_details(ui: &mut Ui, error: &str, theme: &Theme) {
    let title = RichText::new(tr!(popup_unreachable)).size(12.0).strong();
    ui.label(title.color(theme.warn));
    let reason: String = error.chars().take(LONGEST_REASON).collect();
    ui.label(RichText::new(reason).size(11.0).color(theme.text_dim));
}

fn header(ui: &mut Ui, input: &PopupInput<'_>, theme: &Theme) -> bool {
    let size = Vec2::new(ui.available_width(), HEADER_HEIGHT);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let kind = match input.meter {
        Resource::Cpu => IconKind::Cpu,
        Resource::Memory => IconKind::Memory,
        Resource::Disk => IconKind::Disk,
        Resource::Network => IconKind::Network,
    };
    let icon = Rect::from_center_size(area.left_center() + Vec2::new(8.0, 0.0), Vec2::splat(17.0));
    paint_icon(ui.painter(), icon, kind, theme.accent, 1.5);
    let title = match input.machine {
        Some(machine) => format!(tr!(popup_title_fmt), input.meter.label(), machine),
        None => input.meter.label().to_owned(),
    };
    let font = FontId::new(14.0, semibold());
    let title = truncate_text(ui.painter(), &title, &font, area.width() - 64.0);
    ui.put(
        area.shrink2(Vec2::new(HEADER_HEIGHT, 0.0)),
        egui::Label::new(RichText::new(title).font(font).color(theme.text)),
    );
    let corner = Align2::RIGHT_CENTER.align_size_within_rect(Vec2::splat(HEADER_HEIGHT), area);
    let id = ui.scope_id().with("popup_settings");
    let gear = IconKind::Settings;
    ui.scope_builder(egui::UiBuilder::new().max_rect(corner), |ui| {
        icon_button(ui, id, gear, HEADER_HEIGHT, false, tr!(settings), theme).clicked()
    })
    .inner
}

fn footer(ui: &mut Ui, input: &PopupInput<'_>, theme: &Theme) -> Option<PopupAction> {
    let mut action = None;
    ui.separator();
    let title = RichText::new(tr!(meter_show)).size(11.0);
    ui.label(title.color(theme.text_dim));
    if let Some(rule) = rule_editor(ui, input.meter, input.rule, theme) {
        action = Some(PopupAction::Follow(rule));
    }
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
        });
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::MeterPoint;
    use egui::Pos2;
    use heft_core::resources::{
        DiskActivity, DiskVolumeInfo, NetworkSnapshot, ProcessInfo, ProcessTraffic,
        TelemetrySnapshot,
    };
    use std::sync::Arc;

    pub(super) fn volume(name: &str, mount_point: &str) -> DiskVolumeInfo {
        DiskVolumeInfo {
            name: name.into(),
            mount_point: mount_point.into(),
            fs_type: String::new(),
            total_bytes: 100,
            available_bytes: 40,
            used_bytes: 60,
        }
    }

    pub(super) fn sample() -> TelemetrySnapshot {
        let mut sample = TelemetrySnapshot {
            network: Some(NetworkSnapshot::default()),
            volumes: vec![volume("System", "/")],
            ..Default::default()
        };
        sample.cpu.per_core_pct = vec![20.0; 8];
        sample.details.disk = Some(DiskActivity::default());
        sample.details.system_pct = Some(5.0);
        sample.details.user_pct = Some(15.0);
        sample.details.efficiency_cores = Some(4);
        sample
    }

    pub(super) fn process(exe: &str, cpu_pct: f32, memory: u64) -> ProcessInfo {
        ProcessInfo {
            pid: 1,
            name: "helper".into(),
            exe: Some(exe.into()),
            cpu_pct,
            rss_bytes: memory,
            disk_bytes_per_sec: Some(memory),
            network: Some(ProcessTraffic {
                received_per_sec: memory,
                sent_per_sec: 0,
            }),
            ..Default::default()
        }
    }

    fn click_through(meter: Resource, readings: &MachineReadings, room: f32) -> Vec<PopupAction> {
        let ctx = egui::Context::default();
        heft_ui::configure_fonts(&ctx);
        let theme = heft_ui::theme_for(heft_ui::ThemeKind::Obsidian);
        let mut found = Vec::new();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(POPUP_WIDTH, room));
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
                    room,
                };
                result = render_popup(ui, &popup, &theme);
            });
            output.textures_delta.clear();
            result
        };
        let (_, height) = frame(Vec::new());
        assert!(height > 60.0 && height <= room);
        for y in (0..height as usize).step_by(12) {
            for x in [40.0, 80.0, 215.0, 260.0, 275.0] {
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

    fn controls_work_within(room: f32) -> Vec<Vec<PopupAction>> {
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
        let popups = Resource::ALL.map(|meter| click_through(meter, &readings, room));
        for found in &popups {
            for action in [
                PopupAction::Open { search: None },
                PopupAction::Follow(None),
                PopupAction::Follow(Some(MeterRule::default())),
                PopupAction::Settings,
                PopupAction::Quit,
            ] {
                assert!(found.contains(&action), "{action:?}");
            }
        }
        popups.into()
    }

    #[test]
    fn every_popup_opens_its_processes_and_controls() {
        let app = PopupAction::Open {
            search: Some("Maps".into()),
        };
        for found in controls_work_within(900.0) {
            assert!(found.contains(&app));
        }
    }

    #[test]
    fn a_short_screen_keeps_every_control() {
        controls_work_within(400.0);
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
        let found = click_through(Resource::Cpu, &readings, 900.0);
        let searches =
            |action: &PopupAction| matches!(action, PopupAction::Open { search: Some(_) });
        assert!(!found.iter().any(searches));
        assert!(found.contains(&PopupAction::Settings));
    }
}

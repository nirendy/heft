mod cpu;
mod devices;
mod disk;
mod groups;
mod header;
mod memory;
mod network;
mod parts;
mod processes;

use crate::feed::MachineReadings;
use egui::style::ScrollStyle;
use egui::{self, RichText, ScrollArea, Stroke, Ui};
use heft_core::Resource;
use heft_ui::meters::{MarkChoice, MeterLenses, MeterRule, Panel};
use heft_ui::{Theme, cr, tr};
use std::collections::BTreeSet;

pub const POPUP_WIDTH: f32 = 300.0;
pub const POPUP_CORNER: f32 = 12.0;
const LONGEST_REASON: usize = 240;
const EDGE: f32 = 13.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopupAction {
    Open {
        search: Option<String>,
        mark: Option<MarkChoice>,
    },
    Show(Panel),
    GroupBy(Resource, Option<String>),
    Follow(Resource, Option<MeterRule>),
    Grab,
    Move,
    Close,
    Snapshot,
    Settings,
    Quit,
}

impl PopupAction {
    const OPEN: Self = Self::Open {
        search: None,
        mark: None,
    };
}

pub struct PopupInput<'a> {
    pub panel: Panel,
    pub battery_alert_pct: u8,
    pub hidden: &'a BTreeSet<Panel>,
    pub rule: Option<MeterRule>,
    pub machine: Option<&'a str>,
    pub readings: &'a MachineReadings,
    pub room: f32,
    pub pinned: bool,
    pub lenses: Option<&'a dyn MeterLenses>,
    pub group_by: Option<&'a str>,
}

impl PopupInput<'_> {
    fn lens_names(&self) -> Vec<String> {
        self.lenses
            .zip(self.panel.resource())
            .map_or_else(Vec::new, |(lenses, meter)| lenses.names(meter))
    }

    fn lens(&self) -> Option<&str> {
        self.group_by
            .filter(|lens| self.lens_names().iter().any(|name| name == lens))
    }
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
        action = header::header(ui, input, theme);
        action = header::panel_tabs(ui, input, theme).or(action.take());
        ui.spacing_mut().scroll = ScrollStyle::thin();
        ScrollArea::vertical()
            .id_salt(input.panel)
            .auto_shrink([false, true])
            .max_height(ui.available_height())
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                action = readings(ui, input, theme).or(action.take());
            });
    });
    (action, shown.response.rect.height())
}

fn readings(ui: &mut Ui, input: &PopupInput<'_>, theme: &Theme) -> Option<PopupAction> {
    let readings = input.readings;
    if let Some(error) = &readings.error {
        unreachable_details(ui, error, theme);
        return None;
    }
    let latest = readings.latest.as_deref();
    if let Some(sample) = latest {
        match input.panel {
            Panel::Of(Resource::Cpu) => cpu::cpu_details(ui, readings, sample, theme),
            Panel::Of(Resource::Memory) => memory::memory_details(ui, readings, sample, theme),
            Panel::Of(Resource::Disk) => disk::disk_details(ui, readings, sample, theme),
            Panel::Of(Resource::Network) => network::network_details(ui, readings, sample, theme),
            Panel::Gpu => devices::gpu_details(ui, readings, sample, theme),
            Panel::Battery => {
                devices::battery_details(ui, sample, input.battery_alert_pct, theme);
            }
        }
    }
    groups::usage_groups(ui, input, input.panel.resource()?, theme)
}

fn unreachable_details(ui: &mut Ui, error: &str, theme: &Theme) {
    let title = RichText::new(tr!(popup_unreachable)).size(12.0).strong();
    ui.label(title.color(theme.warn));
    let reason: String = error.chars().take(LONGEST_REASON).collect();
    ui.label(RichText::new(reason).size(11.0).color(theme.text_dim));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::MeterPoint;
    use egui::{Pos2, Rect, Vec2};
    use heft_core::resources::{
        DiskActivity, DiskVolumeInfo, NetworkSnapshot, ProcessInfo, ProcessTraffic,
        TelemetrySnapshot,
    };
    use heft_ui::meters::MarkTotal;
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

    struct FakeLenses;

    impl MeterLenses for FakeLenses {
        fn names(&self, _: Resource) -> Vec<String> {
            vec!["Tool".into()]
        }

        fn totals(
            &self,
            _: &str,
            _: Resource,
            _: Option<&TelemetrySnapshot>,
        ) -> Option<Arc<[MarkTotal]>> {
            let total = |mark: Option<&str>, amount| MarkTotal {
                mark: mark.map(str::to_owned),
                amount,
            };
            Some([total(Some("Rust"), 30), total(None, 10)].into())
        }
    }

    static NONE_HIDDEN: BTreeSet<Panel> = BTreeSet::new();

    struct Screen<'a> {
        ctx: egui::Context,
        input: PopupInput<'a>,
        height: f32,
    }

    impl<'a> Screen<'a> {
        fn new(panel: Panel, readings: &'a MachineReadings, room: f32) -> Self {
            let ctx = egui::Context::default();
            heft_ui::configure_fonts(&ctx);
            let mut screen = Self {
                ctx,
                input: PopupInput {
                    panel,
                    battery_alert_pct: 20,
                    hidden: &NONE_HIDDEN,
                    rule: Some(MeterRule { above: Some(80) }),
                    machine: Some("demo"),
                    readings,
                    room,
                    pinned: false,
                    lenses: Some(&FakeLenses),
                    group_by: None,
                },
                height: 0.0,
            };
            screen.frame(Vec::new());
            assert!(screen.height > 60.0 && screen.height <= room);
            screen
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Option<PopupAction> {
            let theme = heft_ui::theme_for(heft_ui::ThemeKind::Obsidian);
            let size = Vec2::new(POPUP_WIDTH, self.input.room);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let mut result = (None, 0.0);
            let mut output = self.ctx.run_ui(input, |ui| {
                result = render_popup(ui, &self.input, &theme);
            });
            output.textures_delta.clear();
            self.height = result.1;
            result.0
        }

        fn button(&mut self, pos: Pos2, pressed: bool) -> Option<PopupAction> {
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ])
        }

        fn click(&mut self, pos: Pos2) -> Option<PopupAction> {
            let pressed = self.button(pos, true);
            self.button(pos, false).or(pressed)
        }

        fn click_everything(&mut self, found: &mut Vec<PopupAction>) {
            for y in (42..self.height as usize).step_by(9) {
                for x in (20..POPUP_WIDTH as usize).step_by(24) {
                    found.extend(self.click(Pos2::new(x as f32, y as f32)));
                }
            }
        }

        fn menu_choices(&mut self, opener: Pos2, found: &mut Vec<PopupAction>) {
            for y in (40..130).step_by(12) {
                for x in (20..POPUP_WIDTH as usize).step_by(20) {
                    self.click(opener);
                    self.frame(Vec::new());
                    found.extend(self.click(Pos2::new(x as f32, y as f32)));
                    self.click(Pos2::new(60.0, 24.0));
                }
            }
        }
    }

    const RULE: Pos2 = Pos2::new(226.0, 24.0);
    const OPEN: Pos2 = Pos2::new(250.0, 24.0);
    const MORE: Pos2 = Pos2::new(274.0, 24.0);

    fn busy_machine() -> MachineReadings {
        let mut sample = sample();
        let maps = "/Applications/Maps.app/Contents/MacOS/Maps";
        sample.processes = vec![process(maps, 4.0, 10)];
        sample.hardware.gpu_pct = Some(30.0);
        sample.hardware.battery_pct = Some(80);
        MachineReadings {
            points: [MeterPoint::default(); 3].into(),
            latest: Some(Arc::new(sample)),
            ..Default::default()
        }
    }

    #[test]
    fn every_panel_reaches_apps_lenses_and_the_other_panels() {
        let readings = busy_machine();
        for meter in Resource::ALL {
            let mut screen = Screen::new(Panel::Of(meter), &readings, 900.0);
            assert_eq!(screen.click(OPEN), Some(PopupAction::OPEN));
            let mut found = Vec::new();
            screen.click_everything(&mut found);
            let app = PopupAction::Open {
                search: Some("Maps".into()),
                mark: None,
            };
            assert!(found.contains(&app));
            assert!(found.contains(&PopupAction::GroupBy(meter, Some("Tool".into()))));
            let others = Panel::ALL.into_iter();
            for other in others.filter(|other| *other != Panel::Of(meter)) {
                assert!(found.contains(&PopupAction::Show(other)));
            }
            screen.input.group_by = Some("Tool");
            found.clear();
            screen.click_everything(&mut found);
            for mark in [Some("Rust".to_owned()), None] {
                let lens = "Tool".to_owned();
                let mark = Some(MarkChoice { lens, mark });
                let search = None;
                assert!(found.contains(&PopupAction::Open { search, mark }));
            }
            assert!(found.contains(&PopupAction::GroupBy(meter, None)));
        }
    }

    #[test]
    fn a_short_screen_keeps_every_control() {
        let readings = busy_machine();
        let mut screen = Screen::new(Panel::Of(Resource::Disk), &readings, 400.0);
        let mut found = Vec::new();
        screen.menu_choices(RULE, &mut found);
        screen.menu_choices(MORE, &mut found);
        for action in [
            PopupAction::Follow(Resource::Disk, None),
            PopupAction::Follow(Resource::Disk, Some(MeterRule::default())),
            PopupAction::Snapshot,
            PopupAction::Settings,
            PopupAction::Quit,
        ] {
            assert!(found.contains(&action), "{action:?}");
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
        let mut screen = Screen::new(Panel::Of(Resource::Cpu), &readings, 900.0);
        let mut found = Vec::new();
        screen.click_everything(&mut found);
        let shows_apps = |action: &PopupAction| matches!(action, PopupAction::Open { .. });
        assert!(!found.iter().any(shows_apps));
        assert_eq!(screen.click(OPEN), Some(PopupAction::OPEN));
    }
}

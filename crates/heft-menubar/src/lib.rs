#[cfg(not(target_os = "macos"))]
mod elsewhere;
mod feed;
#[cfg(any(target_os = "macos", test))]
mod items;
#[cfg(target_os = "macos")]
mod macos;
mod popup;
mod settings;

pub use settings::{
    HostMeters, Machine, MenuBarSettings, Meter, MeterRule, SettingsCardAction, render_host_meters,
    render_meter_menu, render_settings_card,
};

#[cfg(not(target_os = "macos"))]
use elsewhere as native;
#[cfg(target_os = "macos")]
use macos as native;

use egui::{ViewportBuilder, ViewportId, WindowLevel};
use feed::Feed;
use heft_application::monitor::Monitor;
use heft_core::HostId;
use heft_core::resources::{DiskVolumeInfo, TelemetrySnapshot};
use heft_ui::{ThemeKind, theme_for};
use parking_lot::Mutex;
use popup::{POPUP_WIDTH, PopupAction, PopupInput, render_popup};
use std::sync::Arc;

pub const SUPPORTED: bool = cfg!(target_os = "macos");
const POPUP_TITLE: &str = "heft-meter-popup";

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

#[derive(Debug, Clone, PartialEq)]
struct ShownMachine {
    machine: Machine,
    rules: HostMeters,
}

#[derive(Debug, Clone, PartialEq)]
struct Look {
    machines: Vec<ShownMachine>,
    cpu_alert_pct: f32,
    memory_alert_pct: f32,
    theme: ThemeKind,
}

impl Look {
    fn of(input: MenuBarInput<'_>) -> Self {
        let chosen = &input.settings.hosts;
        let shown = |machine: Machine| {
            let rules = chosen.get(&machine.id)?.clone();
            Some(ShownMachine { machine, rules })
        };
        Self {
            machines: input.machines.into_iter().filter_map(shown).collect(),
            cpu_alert_pct: input.cpu_alert_pct,
            memory_alert_pct: input.memory_alert_pct,
            theme: input.theme,
        }
    }

    fn rules_of(&mut self, machine: &HostId) -> Option<&mut HostMeters> {
        let mut machines = self.machines.iter_mut();
        let shown = machines.find(|shown| shown.machine.id == *machine)?;
        Some(&mut shown.rules)
    }
}

struct Link {
    ctx: egui::Context,
    feed: Feed,
    look: Mutex<Look>,
    open: Mutex<Option<(HostId, Meter)>>,
    requests: Mutex<Vec<MenuBarRequest>>,
}

impl Link {
    fn ask(&self, request: MenuBarRequest) {
        self.requests.lock().push(request);
        self.ctx.request_repaint_of(ViewportId::ROOT);
    }
}

pub struct MenuBar(Arc<Link>);

fn popup_id() -> ViewportId {
    ViewportId::from_hash_of(POPUP_TITLE)
}

impl MenuBar {
    pub fn new(ctx: &egui::Context, monitor: &Monitor, input: MenuBarInput<'_>) -> Self {
        let settings = input.settings;
        let look = Look::of(input);
        let link = Arc::new(Link {
            ctx: ctx.clone(),
            feed: Feed::new(monitor, native::refresh_soon),
            look: Mutex::new(look.clone()),
            open: Mutex::new(None),
            requests: Mutex::new(Vec::new()),
        });
        native::install(Arc::clone(&link));
        let bar = Self(link);
        bar.read(settings, &look);
        bar
    }

    fn read(&self, settings: &MenuBarSettings, look: &Look) {
        let ids = look.machines.iter().map(|shown| &shown.machine.id);
        self.0
            .feed
            .follow(ids.map(|id| (id.clone(), settings.interval(id))));
    }

    pub fn follow(&self, input: MenuBarInput<'_>) {
        let settings = input.settings;
        let look = Look::of(input);
        self.read(settings, &look);
        if *self.0.look.lock() != look {
            *self.0.look.lock() = look;
            native::refresh_soon();
        }
    }

    pub fn requests(&self) -> Vec<MenuBarRequest> {
        std::mem::take(&mut *self.0.requests.lock())
    }

    pub fn declare_popup(&self, ctx: &egui::Context) {
        let link = Arc::clone(&self.0);
        let builder = ViewportBuilder::default()
            .with_title(POPUP_TITLE)
            .with_inner_size([POPUP_WIDTH, 420.0])
            .with_decorations(false)
            .with_resizable(false)
            .with_transparent(true)
            .with_has_shadow(true)
            .with_active(false)
            .with_visible(false)
            .with_window_level(WindowLevel::AlwaysOnTop);
        ctx.show_viewport_deferred(popup_id(), builder, move |ui, _| draw_popup(ui, &link));
    }

    pub fn hide_window(&self) {
        native::hide_window();
    }

    pub fn leave_dock(&self) {
        native::leave_dock();
    }
}

impl Drop for MenuBar {
    fn drop(&mut self) {
        native::remove();
    }
}

fn draw_popup(ui: &mut egui::Ui, link: &Link) {
    let Some((machine, meter)) = link.open.lock().clone() else {
        return;
    };
    let theme = theme_for(link.look.lock().theme);
    let name = name_of(link, &machine);
    let readings = link.feed.of(&machine);
    let rule = |look: &mut Look| look.rules_of(&machine)?.get(&meter).copied();
    let input = PopupInput {
        meter,
        rule: rule(&mut link.look.lock()),
        machine: name.as_deref(),
        readings: &readings,
    };
    let (action, height) = render_popup(ui, &input, &theme);
    native::fit_popup(height);
    let Some(action) = action else {
        return;
    };
    let request = match action {
        PopupAction::Quit => return native::quit(),
        PopupAction::Follow(rule) => {
            if let Some(rules) = link.look.lock().rules_of(&machine) {
                match rule {
                    Some(rule) => rules.insert(meter, rule),
                    None => rules.remove(&meter),
                };
            }
            if rule.is_none() {
                native::close_popup();
            }
            native::refresh_soon();
            return link.ask(MenuBarRequest::Follow {
                machine,
                meter,
                rule,
            });
        }
        PopupAction::Settings => MenuBarRequest::Settings,
        PopupAction::Open { search } => MenuBarRequest::Open {
            machine,
            meter,
            search,
        },
    };
    native::close_popup();
    native::show_window();
    link.ask(request);
}

fn name_of(link: &Link, machine: &HostId) -> Option<String> {
    let look = link.look.lock();
    let mut others = look.machines.iter().map(|shown| &shown.machine);
    let found = others.find(|other| other.id == *machine && other.id != HostId::LOCAL)?;
    Some(found.label.clone())
}

fn main_volume(sample: &TelemetrySnapshot) -> Option<&DiskVolumeInfo> {
    let home = dirs::home_dir().filter(|_| !sample.host.is_remote);
    let path = home.map_or("/".into(), |home| home.to_string_lossy().into_owned());
    sample.volume_for_path(&path)
}

fn compact_rate(bytes_per_sec: u64) -> String {
    let kilobytes = bytes_per_sec as f64 / 1000.0;
    if kilobytes < 999.5 {
        format!("{kilobytes:.0} KB/s")
    } else if kilobytes < 99_950.0 {
        format!("{:.1} MB/s", kilobytes / 1000.0)
    } else {
        format!("{:.0} MB/s", kilobytes / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_stay_short_enough_for_the_menu_bar() {
        for (bytes, text) in [
            (0, "0 KB/s"),
            (340_000, "340 KB/s"),
            (999_900, "1.0 MB/s"),
            (12_500_000, "12.5 MB/s"),
            (250_000_000, "250 MB/s"),
        ] {
            assert_eq!(compact_rate(bytes), text);
        }
    }

    #[test]
    fn a_remote_machine_reports_its_own_system_disk() {
        let volume = |mount: &str| DiskVolumeInfo {
            name: mount.into(),
            mount_point: mount.into(),
            fs_type: String::new(),
            total_bytes: 100,
            available_bytes: 40,
            used_bytes: 60,
        };
        let mut sample = TelemetrySnapshot {
            volumes: vec![volume("/"), volume("/backup")],
            ..Default::default()
        };
        sample.host.is_remote = true;
        assert_eq!(main_volume(&sample).unwrap().mount_point, "/");
    }
}

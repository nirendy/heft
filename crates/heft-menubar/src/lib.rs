#![cfg(target_os = "macos")]

mod drawing;
mod feed;
mod items;
mod macos;
mod popup;
mod unfold;

use egui::{ViewportBuilder, ViewportId, WindowLevel};
use feed::Feed;
use heft_application::monitor::Monitor;
use heft_core::resources::{DiskVolumeInfo, TelemetrySnapshot};
use heft_core::{HostId, Resource};
use heft_ui::meters::{
    HostMeters, HostStyle, Machine, MenuBar, MenuBarInput, MenuBarRequest, MenuBarSettings, Panel,
    SharedLenses,
};
use heft_ui::{ThemeKind, theme_for};
use parking_lot::Mutex;
use popup::{POPUP_WIDTH, PopupAction, PopupInput, render_popup};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const POPUP_TITLE: &str = "heft-meter-popup";
const POPUP_ROOM: f32 = 700.0;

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
    battery_alert_pct: u8,
    theme: ThemeKind,
    host_style: HostStyle,
    group_by: BTreeMap<Resource, String>,
    hidden_panels: BTreeSet<Panel>,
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
            battery_alert_pct: input.battery_alert_pct,
            theme: input.theme,
            host_style: input.settings.host_style,
            group_by: input.settings.group_by.clone(),
            hidden_panels: input.settings.hidden_panels.clone(),
        }
    }

    fn lenses_of(&self, machine: &HostId) -> Option<SharedLenses> {
        let mut machines = self.machines.iter();
        let shown = machines.find(|shown| shown.machine.id == *machine)?;
        shown.machine.lenses.clone()
    }

    fn rules_of(&mut self, machine: &HostId) -> Option<&mut HostMeters> {
        let mut machines = self.machines.iter_mut();
        let shown = machines.find(|shown| shown.machine.id == *machine)?;
        Some(&mut shown.rules)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenPopup {
    machine: HostId,
    opened_from: Panel,
    panel: Panel,
    pinned: bool,
}

struct Link {
    ctx: egui::Context,
    feed: Feed,
    look: Mutex<Look>,
    open: Mutex<Option<OpenPopup>>,
    room: Mutex<f32>,
    requests: Mutex<Vec<MenuBarRequest>>,
}

impl Link {
    fn load_disk_for_lens(&self) {
        let Some(open) = self.open.lock().clone() else {
            return;
        };
        if open.panel != Panel::Of(Resource::Disk) {
            return;
        }
        let look = self.look.lock();
        let lens = look.group_by.get(&Resource::Disk);
        let lenses = look.lenses_of(&open.machine);
        let missing = lens
            .zip(lenses)
            .is_some_and(|(lens, lenses)| lenses.0.totals(lens, Resource::Disk, None).is_none());
        drop(look);
        if missing {
            self.ask(MenuBarRequest::LoadDisk(open.machine));
        }
    }

    fn ask(&self, request: MenuBarRequest) {
        self.requests.lock().push(request);
        self.ctx.request_repaint_of(ViewportId::ROOT);
    }
}

struct MeterItems(Arc<Link>);

pub fn attach(ctx: &egui::Context, monitor: &Monitor, input: MenuBarInput<'_>) -> Box<dyn MenuBar> {
    Box::new(MeterItems::new(ctx, monitor, input))
}

fn popup_id() -> ViewportId {
    ViewportId::from_hash_of(POPUP_TITLE)
}

impl MeterItems {
    fn new(ctx: &egui::Context, monitor: &Monitor, input: MenuBarInput<'_>) -> Self {
        let settings = input.settings;
        let look = Look::of(input);
        let link = Arc::new(Link {
            ctx: ctx.clone(),
            feed: Feed::new(monitor, macos::refresh_soon),
            look: Mutex::new(look.clone()),
            open: Mutex::new(None),
            room: Mutex::new(POPUP_ROOM),
            requests: Mutex::new(Vec::new()),
        });
        macos::install(Arc::clone(&link));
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
}

impl MenuBar for MeterItems {
    fn follow(&self, input: MenuBarInput<'_>) {
        let settings = input.settings;
        let look = Look::of(input);
        self.read(settings, &look);
        if *self.0.look.lock() != look {
            *self.0.look.lock() = look;
            macos::refresh_soon();
        }
    }

    fn requests(&self) -> Vec<MenuBarRequest> {
        std::mem::take(&mut *self.0.requests.lock())
    }

    fn declare_popup(&self, ctx: &egui::Context) {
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

    fn hide_window(&self) {
        macos::hide_window();
    }

    fn leave_dock(&self) {
        macos::leave_dock();
    }
}

impl Drop for MeterItems {
    fn drop(&mut self) {
        macos::remove();
    }
}

fn draw_popup(ui: &mut egui::Ui, link: &Link) {
    let Some(open) = link.open.lock().clone() else {
        return;
    };
    let (machine, panel) = (open.machine, open.panel);
    let meter = panel.resource();
    let name = name_of(link, &machine);
    let readings = link.feed.of(&machine);
    let (theme, battery_alert_pct, rule, group_by, lenses, hidden) = {
        let look = &mut *link.look.lock();
        (
            theme_for(look.theme),
            look.battery_alert_pct,
            look.rules_of(&machine)
                .zip(meter)
                .and_then(|(rules, meter)| rules.get(&meter).copied()),
            meter.and_then(|meter| look.group_by.get(&meter).cloned()),
            look.lenses_of(&machine),
            look.hidden_panels.clone(),
        )
    };
    let input = PopupInput {
        panel,
        battery_alert_pct,
        hidden: &hidden,
        rule,
        machine: name.as_deref(),
        readings: &readings,
        room: *link.room.lock(),
        pinned: open.pinned,
        lenses: lenses.as_ref().map(|lenses| &*lenses.0),
        group_by: group_by.as_deref(),
    };
    let (action, height) = render_popup(ui, &input, &theme);
    macos::fit_popup(height);
    if let Some(action) = action {
        answer_popup(link, machine, panel, action);
    }
}

fn answer_popup(link: &Link, machine: HostId, panel: Panel, action: PopupAction) {
    let request = match action {
        PopupAction::Quit => return macos::quit(),
        PopupAction::Close => return macos::dismiss_popup(),
        PopupAction::Grab => return macos::grab_popup(),
        PopupAction::Move => return macos::move_popup(),
        PopupAction::Show(panel) => {
            if let Some(open) = &mut *link.open.lock() {
                open.panel = panel;
            }
            link.load_disk_for_lens();
            return link.ctx.request_repaint_of(popup_id());
        }
        PopupAction::GroupBy(meter, lens) => {
            let mut look = link.look.lock();
            match &lens {
                Some(lens) => look.group_by.insert(meter, lens.clone()),
                None => look.group_by.remove(&meter),
            };
            drop(look);
            link.ask(MenuBarRequest::GroupBy { meter, lens });
            return link.load_disk_for_lens();
        }
        PopupAction::Follow(meter, rule) => {
            if let Some(rules) = link.look.lock().rules_of(&machine) {
                match rule {
                    Some(rule) => rules.insert(meter, rule),
                    None => rules.remove(&meter),
                };
            }
            macos::refresh_soon();
            return link.ask(MenuBarRequest::Follow {
                machine,
                meter,
                rule,
            });
        }
        PopupAction::Snapshot => MenuBarRequest::Snapshot(machine),
        PopupAction::Settings => MenuBarRequest::Settings,
        PopupAction::Open { search, mark } => MenuBarRequest::Open {
            machine,
            panel: match panel {
                Panel::Of(Resource::Disk) if search.is_some() => Panel::Of(Resource::Cpu),
                _ => panel,
            },
            search,
            mark,
        },
    };
    macos::dismiss_popup();
    macos::show_window();
    link.ask(request);
}

fn name_of(link: &Link, machine: &HostId) -> Option<String> {
    let look = link.look.lock();
    let mut others = look.machines.iter().map(|shown| &shown.machine);
    let found = others.find(|other| other.id == *machine && other.id != HostId::LOCAL)?;
    Some(found.label.clone())
}

fn main_path(sample: &TelemetrySnapshot) -> String {
    let home = dirs::home_dir().filter(|_| !sample.host.is_remote);
    home.map_or("/".into(), |home| home.to_string_lossy().into_owned())
}

fn main_volume(sample: &TelemetrySnapshot) -> Option<&DiskVolumeInfo> {
    sample.volume_for_path(&main_path(sample))
}

fn compact_rate(bytes_per_sec: u64) -> String {
    let kibibytes = bytes_per_sec as f64 / 1024.0;
    if kibibytes < 999.5 {
        format!("{kibibytes:.0} KiB/s")
    } else if kibibytes < 102_348.0 {
        format!("{:.1} MiB/s", kibibytes / 1024.0)
    } else {
        format!("{:.0} MiB/s", kibibytes / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heft_ui::meters::{MarkTotal, MeterLenses};
    use std::time::Duration;

    #[test]
    fn rates_stay_short_enough_for_the_menu_bar() {
        for (bytes, text) in [
            (0, "0 KiB/s"),
            (340 << 10, "340 KiB/s"),
            (1023 << 10, "1.0 MiB/s"),
            (25 << 19, "12.5 MiB/s"),
            (250 << 20, "250 MiB/s"),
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

    struct NothingScanned;

    impl MeterLenses for NothingScanned {
        fn names(&self, _: Resource) -> Vec<String> {
            vec!["Tool".into()]
        }

        fn totals(
            &self,
            _: &str,
            _: Resource,
            _: Option<&TelemetrySnapshot>,
        ) -> Option<Arc<[MarkTotal]>> {
            None
        }
    }

    #[test]
    fn choosing_a_disk_lens_saves_the_choice_and_loads_the_last_scan() {
        let machine = Machine {
            id: HostId::LOCAL,
            label: "Demo".into(),
            lenses: Some(SharedLenses(Arc::new(NothingScanned))),
        };
        let link = Arc::new(Link {
            ctx: egui::Context::default(),
            feed: Feed::new(&Monitor::start(), || {}),
            look: Mutex::new(Look {
                machines: vec![ShownMachine {
                    machine,
                    rules: HostMeters::default(),
                }],
                cpu_alert_pct: 90.0,
                memory_alert_pct: 90.0,
                battery_alert_pct: 20,
                theme: ThemeKind::Obsidian,
                host_style: HostStyle::default(),
                group_by: BTreeMap::new(),
                hidden_panels: BTreeSet::new(),
            }),
            open: Mutex::new(Some(OpenPopup {
                machine: HostId::LOCAL,
                opened_from: Panel::Of(Resource::Disk),
                panel: Panel::Of(Resource::Disk),
                pinned: false,
            })),
            room: Mutex::new(POPUP_ROOM),
            requests: Mutex::default(),
        });
        let (answered, wait) = std::sync::mpsc::channel();
        let shared = Arc::clone(&link);
        std::thread::spawn(move || {
            let lens = PopupAction::GroupBy(Resource::Disk, Some("Tool".into()));
            answer_popup(&shared, HostId::LOCAL, Panel::Of(Resource::Disk), lens);
            answered.send(()).ok();
        });
        assert!(wait.recv_timeout(Duration::from_secs(5)).is_ok());
        let requests = std::mem::take(&mut *link.requests.lock());
        assert!(matches!(
            &requests[..],
            [MenuBarRequest::GroupBy { .. }, MenuBarRequest::LoadDisk(_)]
        ));
    }
}

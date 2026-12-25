mod items;

use crate::settings::{AppSettings, Meter};
use crate::state::ResourceTab;
use crate::views::meter_popup::{POPUP_WIDTH, PopupAction, PopupInput, render_meter_popup};
use egui::{ViewportBuilder, ViewportId, WindowLevel};
use heft_application::meters::{MeterReadings, Meters};
use heft_core::resources::{DiskVolumeInfo, TelemetrySnapshot};
use heft_ui::{ThemeKind, theme_for, tr};
use parking_lot::Mutex;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

const POPUP_TITLE: &str = "heft-meter-popup";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuBarRequest {
    Open {
        tab: ResourceTab,
        search: Option<String>,
    },
    Settings,
}

#[derive(Debug, Clone, PartialEq)]
struct Look {
    meters: BTreeSet<Meter>,
    interval: Duration,
    cpu_alert_pct: f32,
    memory_alert_pct: f32,
    theme: ThemeKind,
}

impl Look {
    fn of(settings: &AppSettings) -> Self {
        Self {
            meters: settings.menu_bar.meters.clone(),
            interval: Duration::from_millis(settings.menu_bar.interval_ms.max(500)),
            cpu_alert_pct: settings.cpu_alert_threshold_pct,
            memory_alert_pct: settings.mem_alert_threshold_pct,
            theme: settings.theme,
        }
    }
}

struct Link {
    ctx: egui::Context,
    readings: Arc<Mutex<MeterReadings>>,
    look: Mutex<Look>,
    open: Mutex<Option<Meter>>,
    requests: Mutex<Vec<MenuBarRequest>>,
}

impl Link {
    fn repaint_popup(&self) {
        self.ctx.request_repaint_of(popup_id());
    }

    fn ask(&self, request: MenuBarRequest) {
        self.requests.lock().push(request);
        self.ctx.request_repaint_of(ViewportId::ROOT);
    }
}

pub struct MenuBar {
    link: Arc<Link>,
    meters: Meters,
}

fn popup_id() -> ViewportId {
    ViewportId::from_hash_of(POPUP_TITLE)
}

impl MenuBar {
    pub fn new(ctx: &egui::Context, settings: &AppSettings) -> Self {
        let look = Look::of(settings);
        let meters = Meters::start(look.interval, items::refresh_soon);
        let link = Arc::new(Link {
            ctx: ctx.clone(),
            readings: meters.readings(),
            look: Mutex::new(look),
            open: Mutex::new(None),
            requests: Mutex::new(Vec::new()),
        });
        items::install(Arc::clone(&link), meters.process_switch());
        Self { link, meters }
    }

    pub fn follow(&self, settings: &AppSettings) {
        let look = Look::of(settings);
        let mut current = self.link.look.lock();
        if *current == look {
            return;
        }
        if current.interval != look.interval {
            self.meters.set_interval(look.interval);
        }
        *current = look;
        drop(current);
        items::refresh_soon();
    }

    pub fn requests(&self) -> Vec<MenuBarRequest> {
        std::mem::take(&mut *self.link.requests.lock())
    }

    pub fn declare_popup(&self, ctx: &egui::Context) {
        let link = Arc::clone(&self.link);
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
}

impl Drop for MenuBar {
    fn drop(&mut self) {
        items::remove();
    }
}

fn draw_popup(ui: &mut egui::Ui, link: &Arc<Link>) {
    let Some(meter) = *link.open.lock() else {
        return;
    };
    let look = link.look.lock().clone();
    let readings = link.readings.lock().clone();
    let theme = theme_for(look.theme);
    let input = PopupInput {
        meter,
        readings: &readings,
        interval: look.interval,
    };
    let (action, height) = render_meter_popup(ui, &input, &theme);
    items::fit_popup(height);
    match action {
        None => {}
        Some(PopupAction::Quit) => items::quit(),
        Some(PopupAction::Open { search }) => {
            items::close_popup();
            items::show_window();
            let tab = match meter {
                Meter::Cpu => ResourceTab::Cpu,
                Meter::Memory => ResourceTab::Memory,
                Meter::Disk => ResourceTab::Disk,
                Meter::Network => ResourceTab::HostDashboard,
            };
            link.ask(MenuBarRequest::Open { tab, search });
        }
        Some(PopupAction::Settings) => {
            items::close_popup();
            items::show_window();
            link.ask(MenuBarRequest::Settings);
        }
    }
}

pub fn hide_window() {
    items::hide_window();
}

pub fn leave_dock() {
    items::leave_dock();
}

pub fn main_volume(sample: &TelemetrySnapshot) -> Option<&DiskVolumeInfo> {
    let home = dirs::home_dir()?;
    sample.volume_for_path(&home.to_string_lossy())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Reading {
    caption: String,
    value: String,
    alert: bool,
}

pub fn compact_rate(bytes_per_sec: u64) -> String {
    let kilobytes = bytes_per_sec as f64 / 1000.0;
    if kilobytes < 999.5 {
        format!("{kilobytes:.0} KB/s")
    } else if kilobytes < 99_950.0 {
        format!("{:.1} MB/s", kilobytes / 1000.0)
    } else {
        format!("{:.0} MB/s", kilobytes / 1000.0)
    }
}

fn read_meter(meter: Meter, sample: Option<&TelemetrySnapshot>, look: &Look) -> Reading {
    let percent = |caption: &str, pct: Option<f32>, alert_pct: f32| Reading {
        caption: caption.to_owned(),
        value: pct.map_or_else(
            || tr!(meter_waiting).to_owned(),
            |pct| format!(tr!(meter_pct_fmt), pct),
        ),
        alert: pct.is_some_and(|pct| pct >= alert_pct),
    };
    match meter {
        Meter::Cpu => percent(
            tr!(meter_cpu),
            sample.map(|s| s.cpu.total_pct),
            look.cpu_alert_pct,
        ),
        Meter::Memory => percent(
            tr!(meter_memory),
            sample.map(|s| s.memory.used_pct()),
            look.memory_alert_pct,
        ),
        Meter::Disk => percent(
            tr!(meter_disk),
            sample.and_then(main_volume).map(DiskVolumeInfo::used_pct),
            DISK_ALERT_PCT,
        ),
        Meter::Network => {
            let network = sample.and_then(|s| s.network).unwrap_or_default();
            Reading {
                caption: compact_rate(network.sent_per_sec),
                value: compact_rate(network.received_per_sec),
                alert: false,
            }
        }
    }
}

const DISK_ALERT_PCT: f32 = 95.0;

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
    fn a_meter_warns_only_past_its_threshold() {
        let mut settings = AppSettings::default();
        let mut sample = heft_scanner::LocalTelemetryCollector::new()
            .and_then(|mut collector| collector.collect(&heft_core::HostId::LOCAL, ""))
            .unwrap();
        sample.cpu.total_pct = 84.0;
        let look = Look::of(&settings);
        let cpu = read_meter(Meter::Cpu, Some(&sample), &look);
        assert_eq!((cpu.value.as_str(), cpu.alert), ("84%", false));
        settings.cpu_alert_threshold_pct = 80.0;
        let look = Look::of(&settings);
        assert!(read_meter(Meter::Cpu, Some(&sample), &look).alert);
        assert!(!read_meter(Meter::Cpu, None, &look).alert);
    }
}

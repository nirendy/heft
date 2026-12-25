use super::HeftApp;
use crate::state::{ResourceTab, SettingsSection, machines_in};
use eframe::egui::{self, ViewportCommand};
use heft_core::HostId;
use heft_ui::Theme;
use heft_ui::meters::{MenuBarInput, MenuBarRequest, MenuBarSettings, Meter, render_meter_menu};

pub(super) fn meter_menu(
    row: &egui::Response,
    settings: Option<&MenuBarSettings>,
    host: &HostId,
    tab: ResourceTab,
    theme: &Theme,
) -> Option<MenuBarSettings> {
    let settings = settings.filter(|settings| settings.enabled)?;
    let meter = match tab {
        ResourceTab::Cpu => Meter::Cpu,
        ResourceTab::Memory => Meter::Memory,
        ResourceTab::Disk => Meter::Disk,
        _ => return None,
    };
    let mut edited = settings.clone();
    let menu = egui::Popup::context_menu(row)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| render_meter_menu(ui, &mut edited, host, meter, theme));
    menu.is_some_and(|menu| menu.inner).then_some(edited)
}

impl HeftApp {
    pub(super) fn run_menu_bar(&mut self, ctx: &egui::Context) {
        let Some(attach) = self
            .attach_menu_bar
            .filter(|_| self.settings.menu_bar.enabled)
        else {
            self.menu_bar = None;
            return;
        };
        let input = MenuBarInput {
            settings: &self.settings.menu_bar,
            machines: machines_in(&self.hosts_order, &self.hosts),
            cpu_alert_pct: self.settings.cpu_alert_threshold_pct,
            memory_alert_pct: self.settings.mem_alert_threshold_pct,
            theme: self.settings.theme,
        };
        match &self.menu_bar {
            Some(bar) => bar.follow(input),
            None => self.menu_bar = Some(attach(ctx, &self.worker.monitor, input)),
        }
        let Some(bar) = &self.menu_bar else {
            return;
        };
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            bar.hide_window();
        }
        for request in bar.requests() {
            self.answer_menu_bar(request);
            ctx.request_repaint();
        }
        let shown: Vec<HostId> = self.settings.menu_bar.hosts.keys().cloned().collect();
        for id in shown {
            self.ensure_remote_agent_if_needed(&id);
        }
    }

    fn answer_menu_bar(&mut self, request: MenuBarRequest) {
        let (machine, meter, search) = match request {
            MenuBarRequest::Settings => {
                self.settings_section = SettingsSection::Hosts;
                return self.enter_resource_tab(ResourceTab::Settings);
            }
            MenuBarRequest::Follow {
                machine,
                meter,
                rule,
            } => {
                self.settings.menu_bar.set_rule(&machine, meter, rule);
                return self.persist_settings();
            }
            MenuBarRequest::Open {
                machine,
                meter,
                search,
            } => (machine, meter, search),
        };
        let tab = match meter {
            Meter::Cpu => ResourceTab::Cpu,
            Meter::Memory => ResourceTab::Memory,
            Meter::Disk => ResourceTab::Disk,
            Meter::Network => ResourceTab::HostDashboard,
        };
        self.navigate_host_resource(machine, tab);
        if let Some(search) = search {
            self.pane.search_filter = search;
            self.pane.cpu_sub_page = Default::default();
            self.pane.mem_sub_page = Default::default();
        }
    }

    pub(super) fn place_menu_bar(&mut self, ctx: &egui::Context) {
        let first = !std::mem::replace(&mut self.window_placed, true);
        let Some(bar) = &self.menu_bar else {
            return;
        };
        bar.declare_popup(ctx);
        if first && !self.settings.menu_bar.window_at_start {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            bar.leave_dock();
        }
    }
}

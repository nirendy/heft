use super::HeftApp;
use crate::menu_bar::{MenuBar, MenuBarRequest, hide_window};
use crate::state::ResourceTab;
use eframe::egui::{self, ViewportCommand};
use heft_core::HostId;

impl HeftApp {
    pub(super) fn run_menu_bar(&mut self, ctx: &egui::Context) {
        if !self.settings.menu_bar.enabled {
            self.menu_bar = None;
            return;
        }
        let bar = self
            .menu_bar
            .get_or_insert_with(|| MenuBar::new(ctx, &self.settings));
        bar.follow(&self.settings);
        let requests = bar.requests();
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            hide_window();
        }
        for request in requests {
            match request {
                MenuBarRequest::Settings => self.enter_resource_tab(ResourceTab::Settings),
                MenuBarRequest::Open { tab, search } => {
                    self.navigate_host_resource(HostId::LOCAL, tab);
                    if let Some(search) = search {
                        self.pane.search_filter = search;
                        self.pane.cpu_sub_page = Default::default();
                        self.pane.mem_sub_page = Default::default();
                    }
                }
            }
            ctx.request_repaint();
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
            crate::menu_bar::leave_dock();
        }
    }
}

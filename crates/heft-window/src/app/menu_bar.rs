use super::HeftApp;
use crate::state::{ResourcePage, ResourceTab, SettingsSection, machines_in};
use eframe::egui::{self, ViewportCommand};
use heft_core::resources::TelemetrySnapshot;
use heft_core::{HostId, Resource};
use heft_lenses::{CoverageAudit, LensEngine, LensRoute};
use heft_remote::AgentStatus;
use heft_ui::Theme;
use heft_ui::meters::{
    MarkTotal, MenuBarInput, MenuBarRequest, MenuBarSettings, MeterLenses, SharedLenses,
    render_meter_menu,
};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::sync::Arc;

type ProcessTotals = ((String, Resource, i64), Arc<[MarkTotal]>);

pub(super) struct HostLenses {
    engine: Arc<LensEngine>,
    audit: Option<Arc<CoverageAudit>>,
    latest: Mutex<Option<ProcessTotals>>,
}

impl HostLenses {
    fn is_current(&self, engine: &Arc<LensEngine>, audit: Option<&Arc<CoverageAudit>>) -> bool {
        Arc::ptr_eq(&self.engine, engine)
            && self.audit.as_ref().map(Arc::as_ptr) == audit.map(Arc::as_ptr)
    }

    fn last_scan(&self, lens: &str) -> Option<Arc<[MarkTotal]>> {
        let mut dimensions = self.audit.as_ref()?.dimensions.iter();
        let found = dimensions.find(|dimension| dimension.dimension == lens)?;
        let totals = found.mark_totals.iter();
        Some(largest_first(
            totals.map(|(mark, bytes, _)| (mark.clone(), *bytes)),
        ))
    }

    fn processes(
        &self,
        lens: &str,
        meter: Resource,
        sample: &TelemetrySnapshot,
    ) -> Arc<[MarkTotal]> {
        let mut totals: BTreeMap<Option<String>, u64> = BTreeMap::new();
        for process in &sample.processes {
            let amount = meter.used_by(process);
            if amount > 0 {
                let mark = self.engine.classify_process(process, meter).remove(lens);
                *totals.entry(mark).or_default() += amount;
            }
        }
        largest_first(totals.into_iter())
    }
}

fn largest_first(totals: impl Iterator<Item = (Option<String>, u64)>) -> Arc<[MarkTotal]> {
    let mut totals: Vec<MarkTotal> = totals
        .filter(|(_, amount)| *amount > 0)
        .map(|(mark, amount)| MarkTotal { mark, amount })
        .collect();
    totals.sort_by(|a, b| b.amount.cmp(&a.amount).then_with(|| a.mark.cmp(&b.mark)));
    totals.into()
}

impl MeterLenses for HostLenses {
    fn names(&self, meter: Resource) -> Vec<String> {
        let dimensions = self.engine.config().dimensions_for(meter);
        dimensions.map(|dim| dim.dimension.clone()).collect()
    }

    fn totals(
        &self,
        lens: &str,
        meter: Resource,
        sample: Option<&TelemetrySnapshot>,
    ) -> Option<Arc<[MarkTotal]>> {
        if meter == Resource::Disk {
            return self.last_scan(lens);
        }
        let sample = sample.filter(|sample| !sample.processes.is_empty())?;
        let key = (lens.to_owned(), meter, sample.timestamp_ms);
        let latest = &mut *self.latest.lock();
        if let Some((_, totals)) = latest.as_ref().filter(|(of, _)| *of == key) {
            return Some(Arc::clone(totals));
        }
        let totals = self.processes(lens, meter, sample);
        *latest = Some((key, Arc::clone(&totals)));
        Some(totals)
    }
}

pub(super) fn meter_menu(
    row: &egui::Response,
    settings: Option<&MenuBarSettings>,
    host: &HostId,
    meter: Resource,
    theme: &Theme,
) -> Option<MenuBarSettings> {
    let settings = settings.filter(|settings| settings.enabled)?;
    let mut edited = settings.clone();
    let menu = egui::Popup::context_menu(row)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| render_meter_menu(ui, &mut edited, host, meter, theme));
    menu.is_some_and(|menu| menu.inner).then_some(edited)
}

impl HeftApp {
    fn refresh_menu_lenses(&mut self) {
        let shown = &self.settings.menu_bar.hosts;
        self.menu_lenses.retain(|id, _| shown.contains_key(id));
        for id in shown.keys() {
            let engine = self.lenses_for(id);
            let audit = self.hosts.get(id).and_then(|host| host.scan.audit());
            let known = self.menu_lenses.get(id);
            if known.is_some_and(|known| known.is_current(engine, audit)) {
                continue;
            }
            let lenses = HostLenses {
                engine: Arc::clone(engine),
                audit: audit.cloned(),
                latest: Mutex::default(),
            };
            self.menu_lenses.insert(id.clone(), Arc::new(lenses));
        }
    }

    pub(super) fn run_menu_bar(&mut self, ctx: &egui::Context) {
        let Some(attach) = self
            .attach_menu_bar
            .filter(|_| self.settings.menu_bar.enabled)
        else {
            self.menu_bar = None;
            return;
        };
        self.refresh_menu_lenses();
        let lenses = |id: &HostId| {
            let lenses: Arc<dyn MeterLenses> = self.menu_lenses.get(id)?.clone();
            Some(SharedLenses(lenses))
        };
        let input = MenuBarInput {
            settings: &self.settings.menu_bar,
            machines: machines_in(&self.hosts_order, &self.hosts, lenses),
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
        let shown = self.settings.menu_bar.hosts.keys();
        let is_new = |id: &&HostId| {
            let host = self.hosts.get(id);
            host.is_some_and(|host| matches!(host.agent_status, AgentStatus::Unknown))
        };
        let shown: Vec<HostId> = shown.filter(is_new).cloned().collect();
        for id in shown {
            self.ensure_remote_agent_if_needed(&id);
        }
    }

    fn answer_menu_bar(&mut self, request: MenuBarRequest) {
        let (machine, panel, search, mark) = match request {
            MenuBarRequest::Settings => {
                self.settings_editor.section = SettingsSection::General;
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
            MenuBarRequest::GroupBy { meter, lens } => {
                let groups = &mut self.settings.menu_bar.group_by;
                match lens {
                    Some(lens) => groups.insert(meter, lens),
                    None => groups.remove(&meter),
                };
                return self.persist_settings();
            }
            MenuBarRequest::LoadDisk(machine) => return self.load_saved_disk(machine),
            MenuBarRequest::Snapshot(machine) => {
                self.navigate_host_resource(machine, ResourceTab::Disk);
                return self.open_save_snapshot_modal();
            }
            MenuBarRequest::Open {
                machine,
                panel,
                search,
                mark,
            } => (machine, panel, search, mark),
        };
        let Some(meter) = panel.resource() else {
            return self.navigate_host_resource(machine, ResourceTab::HostDashboard);
        };
        match search {
            Some(search) => self.find_app(machine, meter, search),
            None => self.navigate_host_resource(machine, meter.into()),
        }
        if let Some(choice) = mark {
            let mut route = LensRoute {
                arrange: vec![choice.lens.clone()],
                ..Default::default()
            };
            route.narrow(&choice.lens, choice.mark.as_deref());
            self.pane.route = route;
            self.pane.active_saved_view = None;
            self.pane.search_filter.clear();
            self.pane.set_page(meter, ResourcePage::Live);
            self.pane.show_route();
            let host_id = self.pane.host_id.clone();
            self.rebuild_pane_for_host(&host_id);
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

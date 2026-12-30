mod attention;
mod host_table;

use super::dashboard::{CARD_GAP, even_cards};
use crate::activity_bar::ActivityBar;
use crate::settings::AppSettings;
use crate::state::{DiskGrowth, HostRuntimeState, ResourceTab, disk_growth};
use crate::views::agents::agent_note;
use crate::views::browse::date_text;
use egui::{self, Align, Color32, Label, Layout, RichText, Sense, Ui, Vec2};
use heft_application::UsualHour;
use heft_core::format::format_bytes;
use heft_core::resources::HostInfo;
use heft_core::snapshot::SnapshotMeta;
use heft_core::{HostId, Resource};
use heft_lenses::LensConfig;
use heft_remote::AgentStatus;
use heft_ui::tr;
use heft_ui::{
    IconKind, PillStyle, Theme, ValueRow, badge, card_title, icon_pill_button, page_header,
    pill_button, value_row, with_alpha,
};
use std::cmp::Reverse;
use std::collections::HashMap;

const NARROWEST_CARD: f32 = 300.0;
const LINE_HEIGHT: f32 = 26.0;

pub enum OverviewAction {
    None,
    JumpTo {
        host_id: HostId,
        tab: ResourceTab,
    },
    StartScan {
        host_id: HostId,
        path: String,
    },
    OpenCleanup(HostId),
    ShowGrowth {
        host_id: HostId,
        before: String,
        after: String,
    },
    PollHost(HostId),
    UpdateAgent(HostId),
    FindApp {
        host_id: HostId,
        resource: Resource,
        name: String,
    },
    RefreshAllHosts,
    OpenAddSshModal,
    OpenSaveSnapshotModal,
    ApplyView(String),
    MetersChanged,
}

pub struct OverviewInput<'a> {
    pub fleet: &'a [HostId],
    pub hosts: &'a HashMap<HostId, HostRuntimeState>,
    pub active_host_id: &'a HostId,
    pub snapshots: &'a [SnapshotMeta],
    pub lens_cfg: &'a LensConfig,
}

#[derive(Clone, Copy)]
struct Fleet<'a> {
    hosts: &'a [&'a HostRuntimeState],
    snapshots: &'a [SnapshotMeta],
    settings: &'a AppSettings,
    activity: &'a HashMap<HostId, ActivityBar>,
    theme: &'a Theme,
}

impl Fleet<'_> {
    fn usual(&self, host: &HostRuntimeState) -> Option<&UsualHour> {
        let now_ms = host.telemetry_history.latest()?.timestamp_ms;
        self.activity.get(&host.profile.id)?.usual_at(now_ms)
    }
}

enum Extra<'a> {
    Growth(Vec<(&'a HostRuntimeState, DiskGrowth<'a>)>),
    Cleanup(Vec<&'a HostRuntimeState>),
    Views,
}

pub fn render_overview(
    ui: &mut Ui,
    input: &OverviewInput<'_>,
    settings: &AppSettings,
    activity: &HashMap<HostId, ActivityBar>,
    theme: &Theme,
) -> OverviewAction {
    let hosts = input.fleet.iter().filter_map(|id| input.hosts.get(id));
    let hosts: Vec<&HostRuntimeState> = hosts.collect();
    let mut action = page_buttons(ui, &hosts, theme);
    egui::ScrollArea::vertical()
        .id_salt("overview_fleet_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let fleet = Fleet {
                hosts: &hosts,
                snapshots: input.snapshots,
                settings,
                activity,
                theme,
            };
            let gap = CARD_GAP - ui.spacing().item_spacing.y;
            let chosen = attention::show(ui, fleet);
            ui.add_space(gap);
            let opened = host_table::show(ui, fleet);
            if let Some(chosen) = chosen.or(opened) {
                action = chosen;
            }
            ui.add_space(gap);
            extras(ui, input, &hosts, &mut action, theme);
        });
    action
}

fn page_buttons(ui: &mut Ui, hosts: &[&HostRuntimeState], theme: &Theme) -> OverviewAction {
    let is_live =
        |host: &&&HostRuntimeState| !host.telemetry_history.is_empty() && !host.has_lost_contact();
    let live = hosts.iter().filter(is_live);
    let count = format!(tr!(host_s_live_fmt), hosts.len(), live.count());
    let mut action = OverviewAction::None;
    page_header(ui, IconKind::Activity, tr!(overview), theme, |ui| {
        badge(ui, &count, theme.surface_hi, theme.text_dim);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let id = ui.scope_id();
            let mut button = |icon, label, style, chosen| {
                if icon_pill_button(ui, id.with(label), icon, label, false, style, theme).clicked()
                {
                    action = chosen;
                }
            };
            let (subtle, primary) = (PillStyle::Subtle, PillStyle::Primary);
            let add = OverviewAction::OpenAddSshModal;
            button(IconKind::Plus, tr!(add_ssh_host), subtle, add);
            let save = OverviewAction::OpenSaveSnapshotModal;
            button(IconKind::Snapshot, tr!(snapshot), primary, save);
            let refresh = OverviewAction::RefreshAllHosts;
            button(IconKind::Refresh, tr!(refresh_all), subtle, refresh);
        });
    });
    action
}

fn extras(
    ui: &mut Ui,
    input: &OverviewInput<'_>,
    hosts: &[&HostRuntimeState],
    action: &mut OverviewAction,
    theme: &Theme,
) {
    let growth_of = |host: &&'_ HostRuntimeState| disk_growth(input.snapshots, &host.profile.id);
    let mut growth: Vec<_> = hosts
        .iter()
        .filter_map(|host| Some((*host, growth_of(host)?)))
        .collect();
    growth.sort_by_key(|(_, growth)| Reverse(growth.bytes));
    let is_known = |host: &&&HostRuntimeState| {
        let is_reached = !host.profile.is_remote() || !host.telemetry_history.is_empty();
        is_reached || host.scan.live_disk().is_some()
    };
    let known: Vec<_> = hosts.iter().filter(is_known).copied().collect();
    let extras: Vec<Extra<'_>> = [
        (!growth.is_empty()).then_some(Extra::Growth(growth)),
        (!known.is_empty()).then_some(Extra::Cleanup(known)),
        (!input.lens_cfg.views.is_empty()).then_some(Extra::Views),
    ]
    .into_iter()
    .flatten()
    .collect();
    let count = extras.len();
    even_cards(ui, "extras", count, NARROWEST_CARD, theme, |ui, index| {
        let title = match extras[index] {
            Extra::Growth(_) => tr!(overview_growth),
            Extra::Cleanup(_) => tr!(overview_cleanup),
            Extra::Views => tr!(saved_views),
        };
        card_title(ui, title, theme);
        ui.separator();
        match &extras[index] {
            Extra::Growth(growth) => {
                for (host, growth) in growth {
                    growth_row(ui, host, growth, action, theme);
                }
            }
            Extra::Cleanup(hosts) => {
                for host in hosts {
                    ui.push_id(host.profile.id.as_str(), |ui| {
                        cleanup_row(ui, host, action, theme);
                    });
                }
            }
            Extra::Views => saved_views(ui, input.lens_cfg, action, theme),
        }
    });
}

fn growth_row(
    ui: &mut Ui,
    host: &HostRuntimeState,
    growth: &DiskGrowth<'_>,
    action: &mut OverviewAction,
    theme: &Theme,
) {
    let DiskGrowth {
        before,
        after,
        bytes,
    } = growth;
    let sign = if *bytes < 0 { "−" } else { "+" };
    let name = format!("{} · {}", host.profile.label, after.root_path);
    let row = ValueRow {
        name: &name,
        value: &format!("{sign}{}", format_bytes(bytes.unsigned_abs())),
        hint: &format!(
            tr!(overview_growth_hint_fmt),
            date_text(before.created_at_ms / 1000),
            date_text(after.created_at_ms / 1000)
        ),
        share: None,
    };
    let size = Vec2::new(ui.available_width(), LINE_HEIGHT);
    let (_, response) = ui.allocate_exact_size(size, Sense::click());
    if value_row(ui, response, &row, theme) {
        *action = OverviewAction::ShowGrowth {
            host_id: host.profile.id.clone(),
            before: before.id.clone(),
            after: after.id.clone(),
        };
    }
}

fn cleanup_row(ui: &mut Ui, host: &HostRuntimeState, action: &mut OverviewAction, theme: &Theme) {
    let host_id = &host.profile.id;
    let found = host.scan.cleanables();
    let bytes: u64 = found.iter().map(|finding| finding.bytes).sum();
    let scan_path = host.profile.default_scan_path();
    let (state, hint, button) = if host.scan.running() {
        (tr!(scanning).to_owned(), String::new(), None)
    } else if let Some(tree) = host.scan.live_disk() {
        let (size, files) = (format_bytes(tree.total_bytes()), tree.total_files());
        let scanned = format!(tr!(scanned_files_fmt), size, files);
        let scope = format!(tr!(scan_scope_fmt), tree.root_path);
        let hint = [scope.as_str(), &scanned].join("\n");
        if found.is_empty() {
            (scanned, hint, None)
        } else {
            let bytes = format_bytes(bytes);
            let state = match found.len() {
                1 => format!(tr!(cleanables_one_fmt), bytes),
                count => format!(tr!(cleanables_items_fmt), bytes, count),
            };
            let open = OverviewAction::OpenCleanup(host_id.clone());
            (state, hint, Some((tr!(overview_open_cleanup), open)))
        }
    } else {
        let scan = OverviewAction::StartScan {
            host_id: host_id.clone(),
            path: scan_path.clone(),
        };
        let hint = format!(tr!(scan_scope_fmt), scan_path);
        let state = tr!(overview_not_scanned).to_owned();
        (state, hint, Some((tr!(scan_default_path), scan)))
    };
    ui.horizontal(|ui| {
        ui.set_min_height(LINE_HEIGHT);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some((label, chosen)) = button {
                let id = ui.scope_id().with(label);
                let button = pill_button(ui, id, label, false, PillStyle::Subtle, theme);
                if button.on_hover_text(&hint).clicked() {
                    *action = chosen;
                }
            }
            let state = RichText::new(state).size(11.5).color(theme.text_dim);
            ui.label(state).on_hover_text(hint);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let name = RichText::new(&host.profile.label).size(12.5);
                ui.add(Label::new(name.color(theme.text)).truncate());
            });
        });
    });
}

pub(super) fn saved_views(
    ui: &mut Ui,
    lenses: &LensConfig,
    action: &mut OverviewAction,
    theme: &Theme,
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(6.0);
        for view in &lenses.views {
            let id = ui.scope_id().with(("saved_view", &view.name));
            let button = pill_button(ui, id, &view.name, false, PillStyle::Subtle, theme);
            if button
                .on_hover_text(view.route.arrange.join(" → "))
                .clicked()
            {
                *action = OverviewAction::ApplyView(view.name.clone());
            }
        }
    });
}

pub(super) fn host_icon(host: &HostRuntimeState) -> IconKind {
    if host.profile.is_remote() {
        IconKind::HostRemote
    } else {
        IconKind::HostLocal
    }
}

fn connection<'a>(host: &'a HostRuntimeState, theme: &Theme) -> (&'a str, Color32) {
    if host.has_lost_contact() {
        return (tr!(cannot_connect), theme.warn);
    }
    if !host.profile.is_remote() {
        return (tr!(local), theme.ok);
    }
    match &host.agent_status {
        AgentStatus::Ready(_) if host.telemetry_used_agent => (tr!(ssh_agent), theme.ok),
        AgentStatus::Ready(_) => (tr!(ssh_posix), theme.ok),
        AgentStatus::Installing(message) => (message.as_str(), theme.accent),
        AgentStatus::Outdated(_) => (tr!(old_agent), theme.warn),
        AgentStatus::Missing(_) => (tr!(ssh_posix), theme.warn),
        AgentStatus::Unreachable(_) => (tr!(cannot_connect), theme.warn),
        AgentStatus::Unknown => (tr!(not_polled), theme.text_faint),
    }
}

fn connection_badge(ui: &mut Ui, host: &HostRuntimeState, theme: &Theme) {
    let (label, color) = connection(host, theme);
    let fill = if color == theme.text_faint {
        theme.surface_hi
    } else {
        with_alpha(color, 0.20)
    };
    let shown = badge(ui, label, fill, color);
    if let Some(note) = agent_note(&host.agent_status) {
        shown.on_hover_text(note);
    }
}

pub(super) fn host_badges(
    ui: &mut Ui,
    host: &HostRuntimeState,
    snapshots: &[SnapshotMeta],
    hostname_room: f32,
    theme: &Theme,
) {
    if let Some(sample) = host.telemetry_history.latest() {
        let HostInfo {
            hostname, os, arch, ..
        } = &sample.host;
        let about = |hostname: &str| format!(tr!(host_about_fmt), hostname, os, arch);
        let font = egui::FontId::proportional(11.0);
        let short = heft_ui::truncate_text(ui.painter(), hostname, &font, hostname_room);
        let shown = badge(ui, &about(&short), theme.surface_hi, theme.text_dim);
        if short != *hostname {
            shown.on_hover_text(about(hostname));
        }
    }
    connection_badge(ui, host, theme);
    let saved = snapshots.iter().filter(|s| s.host_id == host.profile.id);
    let saved = saved.count();
    if saved > 0 {
        let label = format!(tr!(snap_fmt), host_snaps = saved);
        badge(ui, &label, theme.surface_hi, theme.text_dim);
    }
}

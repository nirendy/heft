use super::{Fleet, OverviewAction};
use crate::host_reading::{Reading, overload, pct_and_limit, usual_shares};
use crate::state::{DiskGrowth, HostRuntimeState, ResourceTab, disk_growth};
use crate::views::agents::agent_note;
use crate::views::browse::date_text;
use crate::views::dashboard::OLDEST_PROCESSES_MS;
use chrono::{Local, TimeZone};
use egui::{
    Align, Color32, Label, Layout, RichText, Sense, Ui, Vec2,
    text::{LayoutJob, TextFormat},
};
use heft_core::Resource;
use heft_core::format::format_bytes;
use heft_core::resources::{DiskVolumeInfo, heaviest_apps};
use heft_core::snapshot::SnapshotMeta;
use heft_remote::AgentStatus;
use heft_ui::meters::Panel;
use heft_ui::readings::{disk_alert, low_battery, power_state};
use heft_ui::{
    IconKind, PillStyle, Theme, card, card_title, dim_note, paint_icon, pill_button, semibold, tr,
};

const ROW_HEIGHT: f32 = 26.0;
const WIDEST_NAME: f32 = 230.0;
const NAMED_APPS: usize = 3;

struct Problem {
    icon: IconKind,
    color: Color32,
    name: String,
    fact: String,
    detail: String,
    button: String,
    action: OverviewAction,
}

struct Watch<'a> {
    host: &'a HostRuntimeState,
    fleet: Fleet<'a>,
}

impl Watch<'_> {
    fn problems(&self) -> Vec<Problem> {
        if self.host.has_lost_contact() {
            return self.old_agent().into_iter().collect();
        }
        let loads = [Resource::Cpu, Resource::Memory].into_iter();
        loads
            .filter_map(|resource| self.load(resource))
            .chain(self.disks())
            .chain(self.battery())
            .chain(self.old_agent())
            .collect()
    }

    fn is_over_a_limit(&self) -> bool {
        let (settings, theme) = (self.fleet.settings, self.fleet.theme);
        let path = self.host.main_path();
        Panel::ALL.into_iter().any(|panel| {
            let reading = Reading::of(panel, self.host, path, settings, theme);
            reading.is_some_and(|reading| reading.is_urgent)
        })
    }

    fn problem(&self, panel: Panel, color: Color32, fact: String, detail: String) -> Problem {
        let (profile, label) = (&self.host.profile, panel.label());
        Problem {
            icon: panel.icon(),
            color,
            name: format!(tr!(attention_name_fmt), profile.label, label),
            fact,
            detail,
            button: format!(tr!(dashboard_open_fmt), label),
            action: OverviewAction::JumpTo {
                host_id: profile.id.clone(),
                tab: ResourceTab::from(panel),
            },
        }
    }

    fn battery(&self) -> Option<Problem> {
        let hardware = &self.host.telemetry_history.latest()?.hardware;
        let alert_pct = self.fleet.settings.battery_alert_threshold_pct;
        if !low_battery(hardware, alert_pct) {
            return None;
        }
        let mut fact = format!(tr!(attention_now_fmt), hardware.battery_pct?);
        if let Some(state) = power_state(hardware, alert_pct) {
            fact += &format!(tr!(attention_state_fmt), state);
        }
        let color = self.fleet.theme.warn;
        Some(self.problem(Panel::Battery, color, fact, String::new()))
    }

    fn disks(&self) -> Vec<Problem> {
        let Some(sample) = self.host.telemetry_history.latest() else {
            return Vec::new();
        };
        let paths = ["/", self.host.main_path()].into_iter();
        let mut volumes: Vec<_> = paths
            .filter_map(|path| sample.volume_for_path(path))
            .collect();
        volumes.dedup_by_key(|volume| &volume.mount_point);
        let growth = disk_growth(self.fleet.snapshots, &self.host.profile.id);
        let growth = growth.filter(|growth| growth.bytes > 0);
        let problem = |volume: &DiskVolumeInfo| {
            let used = volume.used_pct();
            let color = disk_alert(used, self.fleet.theme)?;
            let (mount, free) = (&volume.mount_point, format_bytes(volume.available_bytes));
            let fact = if mount == "/" {
                format!(tr!(attention_disk_fmt), used, free)
            } else {
                format!(tr!(attention_volume_fmt), mount, used, free)
            };
            let is_there = |growth: &&DiskGrowth<'_>| {
                let scanned = sample.volume_for_path(&growth.after.root_path);
                scanned.is_some_and(|scanned| scanned.mount_point == *mount)
            };
            let detail = growth.as_ref().filter(is_there).map(|growth| {
                let when = |scan: &SnapshotMeta| date_text(scan.created_at_ms / 1000);
                let (before, after) = (when(growth.before), when(growth.after));
                let bytes = format_bytes(growth.bytes.unsigned_abs());
                format!(
                    tr!(attention_grew_fmt),
                    growth.after.root_path, bytes, before, after
                )
            });
            let detail = detail.unwrap_or_default();
            Some(self.problem(Panel::Of(Resource::Disk), color, fact, detail))
        };
        volumes.into_iter().filter_map(problem).collect()
    }

    fn load(&self, resource: Resource) -> Option<Problem> {
        let history = &self.host.telemetry_history;
        let (pct, limit) = pct_and_limit(resource, self.fleet.settings)?;
        let load = overload(history, pct, limit)?;
        let since = load.since_ms;
        let since = since.and_then(|at_ms| Local.timestamp_millis_opt(at_ms).single());
        let mut fact = match since {
            Some(since) => {
                let since = since.format("%H:%M");
                format!(tr!(attention_since_fmt), load.pct, since)
            }
            None => format!(tr!(attention_now_fmt), load.pct),
        };
        let sample = history.latest()?;
        let usual = self.fleet.usual(self.host);
        let usual = usual.and_then(|usual| usual_shares(resource, sample, usual));
        if let Some([low, high]) = usual {
            fact += &format!(tr!(attention_usually_fmt), low * 100.0, high * 100.0);
        }
        let processes = history.recent_processes(OLDEST_PROCESSES_MS);
        let cores = sample.host.core_count.max(1) as u64;
        let shared_by = if resource == Resource::Cpu { cores } else { 1 };
        let named = |(app, used): (&str, u64)| {
            format!("{app} ({})", resource.unit().format(used / shared_by))
        };
        let apps = heaviest_apps(processes, resource, NAMED_APPS);
        let apps: Vec<String> = apps.into_iter().map(named).collect();
        let detail = if apps.is_empty() {
            String::new()
        } else {
            format!(tr!(attention_mostly_fmt), apps.join(", "))
        };
        let color = self.fleet.theme.danger;
        Some(self.problem(Panel::Of(resource), color, fact, detail))
    }

    fn old_agent(&self) -> Option<Problem> {
        let host = self.host;
        let is_old = matches!(host.agent_status, AgentStatus::Outdated(_));
        is_old.then(|| Problem {
            icon: IconKind::HostRemote,
            color: self.fleet.theme.warn,
            name: host.profile.label.clone(),
            fact: tr!(attention_old_agent).to_owned(),
            detail: agent_note(&host.agent_status)
                .unwrap_or_default()
                .to_owned(),
            button: tr!(update_agent).to_owned(),
            action: OverviewAction::UpdateAgent(host.profile.id.clone()),
        })
    }
}

impl Problem {
    fn show(self, ui: &mut Ui, theme: &Theme) -> Option<OverviewAction> {
        let mut wants_action = false;
        let id = ui.scope_id().with("attention");
        ui.separator();
        ui.horizontal(|ui| {
            ui.set_min_height(ROW_HEIGHT);
            let (icon, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
            paint_icon(ui.painter(), icon, self.icon, self.color, 1.45);
            let width = (ui.available_width() * 0.28).min(WIDEST_NAME);
            let size = Vec2::new(width, ROW_HEIGHT);
            ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(width);
                let name = RichText::new(&self.name).family(semibold()).size(12.5);
                ui.add(Label::new(name.color(theme.text)).truncate());
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let style = PillStyle::Subtle;
                wants_action = pill_button(ui, id, &self.button, false, style, theme).clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let part = |color| TextFormat::simple(egui::FontId::proportional(12.5), color);
                    let mut text = LayoutJob::default();
                    text.append(&self.fact, 0.0, part(theme.text));
                    text.append(&self.detail, 10.0, part(theme.text_dim));
                    ui.add(Label::new(text).truncate());
                });
            });
        });
        wants_action.then_some(self.action)
    }
}

#[derive(Default)]
struct Rest {
    calm: usize,
    peaking: usize,
    lost: usize,
    silent: usize,
}

impl Rest {
    fn text(&self, has_problems: bool) -> String {
        let calm = if has_problems {
            let many = format!(tr!(attention_other_many_fmt), self.calm);
            (self.calm, tr!(attention_other_one), many)
        } else {
            let many = format!(tr!(attention_nothing_many_fmt), self.calm);
            (self.calm, tr!(attention_nothing_one), many)
        };
        let peaking = format!(tr!(attention_peaking_many_fmt), self.peaking);
        let lost = format!(tr!(attention_lost_many_fmt), self.lost);
        let silent = format!(tr!(attention_silent_many_fmt), self.silent);
        let sentences = [
            calm,
            (self.peaking, tr!(attention_peaking_one), peaking),
            (self.lost, tr!(attention_lost_one), lost),
            (self.silent, tr!(attention_silent_one), silent),
        ];
        let said = sentences
            .into_iter()
            .filter_map(|(count, one, many)| match count {
                0 => None,
                1 => Some(one.to_owned()),
                _ => Some(many),
            });
        said.collect::<Vec<_>>().join(" ")
    }
}

pub(super) fn show(ui: &mut Ui, fleet: Fleet<'_>) -> Option<OverviewAction> {
    let theme = fleet.theme;
    let mut problems = Vec::new();
    let mut rest = Rest::default();
    for host in fleet.hosts {
        let watch = Watch { host, fleet };
        let found = watch.problems();
        if host.telemetry_history.is_empty() {
            rest.silent += 1;
        } else if host.has_lost_contact() {
            rest.lost += 1;
        } else if watch.is_over_a_limit() && found.is_empty() {
            rest.peaking += 1;
        } else if found.is_empty() {
            rest.calm += 1;
        }
        problems.extend(found);
    }
    problems.sort_by_key(|problem| problem.color != theme.danger);
    let rest = rest.text(!problems.is_empty());
    let mut action = None;
    card(ui, theme, |ui| {
        ui.set_min_width(ui.available_width());
        card_title(ui, tr!(attention_title), theme);
        ui.spacing_mut().item_spacing.y = 4.0;
        for (index, problem) in problems.into_iter().enumerate() {
            let chosen = ui.push_id(index, |ui| problem.show(ui, theme)).inner;
            action = chosen.or(action.take());
        }
        if !rest.is_empty() {
            ui.separator();
            dim_note(ui, &rest, theme);
        }
    });
    action
}

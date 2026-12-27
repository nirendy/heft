use crate::views::browse::date_text;
use egui::{
    Align, Color32, ComboBox, Frame, Layout, Margin, ProgressBar, Rect, RichText, Sense, Ui, Vec2,
};
use heft_application::{Keep, Saved, SavedKind, StorageRule, StorageRules, StorageUse};
use heft_core::format::format_bytes;
use heft_ui::{PillStyle, Theme, card, cr, pill_button, tr, with_alpha};
use std::collections::BTreeMap;
use std::path::Path;

const LIMITS_MIB: [u64; 6] = [100, 250, 500, 1024, 5 * 1024, 10 * 1024];
const RECENT_MS: i64 = 30 * 24 * 3_600_000;
const NAMED_OTHERS: usize = 3;
const NAMED_HOSTS: usize = 4;

#[derive(Default)]
pub struct StoragePage {
    pub usage: Option<StorageUse>,
    pub is_current: bool,
    proposed: Option<(SavedKind, StorageRule)>,
}

pub enum StorageAction {
    RulesChanged,
    OpenFolder(String),
}

impl StoragePage {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        rules: &mut StorageRules,
        theme: &Theme,
    ) -> Option<StorageAction> {
        let mut action = None;
        card(ui, theme, |ui| {
            let Some(usage) = &self.usage else {
                ui.label(RichText::new(tr!(measuring_storage)).color(theme.text_dim));
                return;
            };
            render_total(ui, usage, theme);
            for kind in SavedKind::ALL {
                ui.separator();
                let row = SavedRow {
                    kind,
                    saved: usage.of(kind),
                    rule: rules.of(kind),
                    color: color_of(kind, theme),
                };
                ui.push_id(kind, |ui| {
                    let proposed = self.proposed.filter(|(of, _)| *of == kind);
                    let mut rule = proposed.map_or(row.rule, |(_, rule)| rule);
                    row.show(ui, &usage.saved_folder, &mut rule, &mut action, theme);
                    if rule == row.rule {
                        self.proposed = self.proposed.filter(|(of, _)| *of != kind);
                        return;
                    }
                    self.proposed = Some((kind, rule));
                    let answer = match row.surplus(rule).as_slice() {
                        [] => Some(true),
                        surplus => confirm_removal(ui, rule.keep, surplus, theme),
                    };
                    if answer.is_some() {
                        self.proposed = None;
                    }
                    if answer == Some(true) {
                        rules.set(kind, rule);
                        action = Some(StorageAction::RulesChanged);
                    }
                });
            }
            ui.separator();
            let history = Heading {
                title: tr!(free_space_history),
                summary: format_bytes(usage.free_space_history),
                details: tr!(free_space_history_hint).to_owned(),
                color: theme.ok,
            };
            history.show(ui, theme, |_| {});
            ui.separator();
            let others = Heading {
                title: tr!(settings_and_other_files),
                summary: format_bytes(total_of(&usage.other)),
                details: largest(&usage.other, NAMED_OTHERS),
                color: theme.neutral,
            };
            others.show(ui, theme, |ui| {
                open_button(ui, &usage.other_folder, &mut action, theme);
            });
        });
        action
    }

    pub fn forget_choice(&mut self) {
        self.proposed = None;
    }
}

struct Heading {
    title: &'static str,
    summary: String,
    details: String,
    color: Color32,
}

impl Heading {
    fn show(&self, ui: &mut Ui, theme: &Theme, controls: impl FnOnce(&mut Ui)) {
        let small = |text: &str| RichText::new(text).size(11.5).color(theme.text_dim);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, self.color);
                    let title = RichText::new(self.title).size(13.0).strong();
                    ui.label(title.color(theme.text));
                });
                ui.label(small(&self.summary));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), controls);
        });
        if !self.details.is_empty() {
            ui.label(small(&self.details));
        }
    }
}

struct SavedRow<'a> {
    kind: SavedKind,
    saved: Vec<&'a Saved>,
    rule: StorageRule,
    color: Color32,
}

impl SavedRow<'_> {
    fn bytes(&self) -> u64 {
        self.saved.iter().map(|item| item.bytes).sum()
    }

    fn surplus(&self, rule: StorageRule) -> Vec<&Saved> {
        rule.surplus(&self.saved, now_ms())
    }

    fn show(
        &self,
        ui: &mut Ui,
        folder: &Path,
        rule: &mut StorageRule,
        action: &mut Option<StorageAction>,
        theme: &Theme,
    ) {
        let heading = Heading {
            title: match self.kind {
                SavedKind::DiskScan => tr!(disk_scans),
                SavedKind::Activity => tr!(activity_snapshots),
            },
            summary: self.summary(),
            details: self.pace(),
            color: self.color,
        };
        heading.show(ui, theme, |ui| {
            limit_menu(ui, &mut rule.limit_mib);
            keep_menu(ui, &mut rule.keep);
            open_button(ui, folder, action, theme);
        });
        let hosts = self.by_host();
        if !hosts.is_empty() {
            ui.label(RichText::new(hosts).size(11.5).color(theme.text_dim));
        }
        if let Some(limit) = self.rule.limit_bytes() {
            let share = self.bytes() as f32 / limit as f32;
            let fill = if share > 1.0 { theme.warn } else { self.color };
            let bar = ProgressBar::new(share.min(1.0)).desired_height(6.0);
            ui.add_space(4.0);
            ui.add(bar.fill(fill));
            if share > 1.0 {
                let reason = RichText::new(tr!(protected_over_limit)).size(11.5);
                ui.label(reason.color(theme.warn));
            }
        }
    }

    fn summary(&self) -> String {
        let bytes = format_bytes(self.bytes());
        let count = self.saved.len();
        match self.rule.limit_bytes() {
            Some(limit) => {
                let limit = format_bytes(limit);
                format!(
                    tr!(saved_of_limit_fmt),
                    bytes = bytes,
                    limit = limit,
                    count = count
                )
            }
            None => format!(tr!(saved_size_fmt), bytes = bytes, count = count),
        }
    }

    fn pace(&self) -> String {
        let Some(each) = self.bytes().checked_div(self.saved.len() as u64) else {
            return tr!(nothing_saved).to_owned();
        };
        let since = now_ms() - RECENT_MS;
        let recent = self.saved.iter();
        let recent = recent.filter(|item| item.meta.created_at_ms >= since);
        let recent: u64 = recent.map(|item| item.bytes).sum();
        let mut parts = vec![
            format!(tr!(size_of_each_fmt), bytes = format_bytes(each)),
            format!(tr!(last_month_fmt), bytes = format_bytes(recent)),
        ];
        if let Some(limit) = self.rule.limit_bytes() {
            let room = limit.saturating_sub(self.bytes()) / each.max(1);
            parts.push(format!(tr!(room_for_fmt), count = room));
        }
        parts.join("  ·  ")
    }

    fn by_host(&self) -> String {
        let mut hosts: BTreeMap<_, (String, u64)> = BTreeMap::new();
        for item in &self.saved {
            let host = hosts.entry(&item.meta.host_id).or_default();
            host.0.clone_from(&item.meta.host_name);
            host.1 += item.bytes;
        }
        if hosts.len() < 2 {
            return String::new();
        }
        let mut hosts: Vec<_> = hosts.into_values().collect();
        hosts.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
        largest(&hosts, NAMED_HOSTS)
    }
}

fn render_total(ui: &mut Ui, usage: &StorageUse, theme: &Theme) {
    let bytes_of = |kind| usage.of(kind).iter().map(|item| item.bytes).sum::<u64>();
    let kinds = SavedKind::ALL.map(|kind| (color_of(kind, theme), bytes_of(kind)));
    let mut parts = kinds.to_vec();
    parts.push((theme.ok, usage.free_space_history));
    parts.push((theme.neutral, total_of(&usage.other)));
    let total: u64 = parts.iter().map(|(_, bytes)| bytes).sum();

    ui.horizontal(|ui| {
        let title = RichText::new(tr!(space_heft_uses)).size(14.0).strong();
        ui.label(title.color(theme.text));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let total = RichText::new(format_bytes(total)).size(16.0).strong();
            ui.label(total.color(theme.text));
        });
    });
    let hint = RichText::new(tr!(space_heft_uses_hint)).size(11.5);
    ui.label(hint.color(theme.text_dim));
    ui.add_space(6.0);
    let size = Vec2::new(ui.available_width(), 8.0);
    let (bar, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(bar, cr(4.0), theme.surface_hi);
    let mut left = bar.left();
    for (color, bytes) in parts.into_iter().filter(|(_, bytes)| *bytes > 0) {
        let width = bar.width() * bytes as f32 / total as f32;
        let part = Rect::from_min_size(egui::pos2(left, bar.top()), Vec2::new(width, 8.0));
        let gap = if width > 4.0 { 1.0 } else { 0.0 };
        ui.painter()
            .rect_filled(part.shrink2(Vec2::new(gap, 0.0)), cr(3.0), color);
        left += width;
    }
    ui.add_space(6.0);
}

fn confirm_removal(ui: &mut Ui, keep: Keep, surplus: &[&Saved], theme: &Theme) -> Option<bool> {
    let bytes: u64 = surplus.iter().map(|item| item.bytes).sum();
    let times = surplus.iter().map(|item| item.meta.created_at_ms);
    let day = |at_ms: Option<i64>| date_text(at_ms.unwrap_or_default() / 1000);
    let details = format!(
        tr!(removal_fmt),
        count = surplus.len(),
        bytes = format_bytes(bytes),
        from = day(times.clone().min()),
        to = day(times.max())
    );
    let mut answer = None;
    ui.add_space(4.0);
    Frame::new()
        .fill(with_alpha(theme.danger, 0.12))
        .corner_radius(cr(6.0))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.label(RichText::new(details).size(12.0).color(theme.text));
            let small = |text| RichText::new(text).size(11.5).color(theme.text_dim);
            if keep == Keep::FewerWithAge {
                ui.label(small(tr!(keep_fewer_hint)));
            }
            ui.label(small(tr!(removal_hint)));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let mut button = |label: &str, style| {
                    let id = ui.scope_id().with(label);
                    pill_button(ui, id, label, false, style, theme).clicked()
                };
                if button(tr!(remove_and_apply), PillStyle::Danger) {
                    answer = Some(true);
                }
                if button(tr!(cancel), PillStyle::Ghost) {
                    answer = Some(false);
                }
            });
        });
    answer
}

fn keep_menu(ui: &mut Ui, keep: &mut Keep) {
    ComboBox::from_id_salt("keep")
        .selected_text(keep_label(*keep))
        .width(150.0)
        .show_ui(ui, |ui| {
            for option in Keep::ALL {
                let choice = ui.selectable_value(keep, option, keep_label(option));
                if option == Keep::FewerWithAge {
                    choice.on_hover_text(tr!(keep_fewer_hint));
                }
            }
        });
}

fn limit_menu(ui: &mut Ui, limit: &mut Option<u64>) {
    let label = |limit: Option<u64>| {
        limit.map_or_else(
            || tr!(no_limit).to_owned(),
            |mib| format!(tr!(up_to_fmt), bytes = format_bytes(mib * 1024 * 1024)),
        )
    };
    ComboBox::from_id_salt("limit")
        .selected_text(label(*limit))
        .width(110.0)
        .show_ui(ui, |ui| {
            for option in std::iter::once(None).chain(LIMITS_MIB.map(Some)) {
                ui.selectable_value(limit, option, label(option));
            }
        });
}

fn open_button(ui: &mut Ui, folder: &Path, action: &mut Option<StorageAction>, theme: &Theme) {
    let id = ui.scope_id().with("open_folder");
    let button = pill_button(ui, id, tr!(open), false, PillStyle::Subtle, theme);
    let folder = folder.to_string_lossy();
    if button.on_hover_text(folder.as_ref()).clicked() {
        *action = Some(StorageAction::OpenFolder(folder.into_owned()));
    }
}

fn keep_label(keep: Keep) -> &'static str {
    match keep {
        Keep::Everything => tr!(keep_everything),
        Keep::FewerWithAge => tr!(keep_fewer),
        Keep::Year => tr!(keep_year),
        Keep::ThreeMonths => tr!(keep_three_months),
        Keep::Month => tr!(keep_month),
    }
}

fn color_of(kind: SavedKind, theme: &Theme) -> Color32 {
    match kind {
        SavedKind::DiskScan => theme.accent,
        SavedKind::Activity => theme.accent2,
    }
}

fn total_of(sizes: &[(String, u64)]) -> u64 {
    sizes.iter().map(|(_, bytes)| bytes).sum()
}

fn largest(sizes: &[(String, u64)], most: usize) -> String {
    let named = sizes.iter().take(most);
    let named: Vec<_> = named
        .map(|(name, bytes)| format!("{name} {}", format_bytes(*bytes)))
        .collect();
    named.join("  ·  ")
}

fn now_ms() -> i64 {
    chrono::Local::now().timestamp_millis()
}

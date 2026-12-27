use crate::views::browse::date_text;
use egui::{
    Align, Align2, Color32, ComboBox, FontId, Frame, Layout, Margin, Mesh, Painter, Pos2, Rect,
    RichText, Sense, Shape, Stroke, Ui, Vec2, pos2,
};
use heft_application::{
    Amounts, ForecastPoint, Keep, Saved, SavedKind, ScanPace, StoragePlan, StorageRules, StorageUse,
};
use heft_core::HostId;
use heft_core::format::format_bytes;
use heft_ui::{PillStyle, Theme, card, cr, pill_button, toggle_switch, tr, with_alpha};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const CHART_HEIGHT: f32 = 110.0;
const AMOUNT_WIDTH: f32 = 96.0;
const HOST_NAME_WIDTH: f32 = 150.0;
const HOST_AMOUNT_WIDTH: f32 = 240.0;

#[derive(Default)]
pub struct StoragePage {
    usage: Option<StorageUse>,
    pub is_current: bool,
    pace: ScanPace,
    proposed: Option<(SavedKind, Keep)>,
    forecast: Option<Forecast>,
}

struct Forecast {
    plan: StoragePlan,
    points: Vec<ForecastPoint>,
}

pub enum StorageAction {
    RulesChanged(PathBuf),
    SettingsChanged,
    OpenFolder(String),
}

pub struct StorageSettings<'a> {
    pub rules: &'a mut BTreeMap<PathBuf, StorageRules>,
    pub most_scan_items: &'a mut usize,
    pub includes_activity_history: &'a mut bool,
}

impl StorageSettings<'_> {
    fn rules_of(&self, folder: &Path) -> StorageRules {
        self.rules.get(folder).copied().unwrap_or_default()
    }
}

impl StoragePage {
    pub fn measured(&mut self, usage: StorageUse) {
        self.usage = Some(usage);
        self.forecast = None;
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        mut settings: StorageSettings<'_>,
        host_name: impl Fn(&HostId) -> Option<String>,
        theme: &Theme,
    ) -> Option<StorageAction> {
        let mut action = None;
        let Some(usage) = self.usage.take() else {
            card(ui, theme, |ui| {
                ui.label(RichText::new(tr!(measuring_storage)).color(theme.text_dim));
            });
            return None;
        };
        let points = self.forecast(&usage, &settings);
        if let [now, .., in_a_year] = points.as_slice() {
            card(ui, theme, |ui| {
                render_total(ui, now, in_a_year, theme);
                if in_a_year.total() > 0 {
                    render_chart(ui, &points, theme);
                }
                self.render_pace(ui, theme);
            });
            ui.add_space(10.0);
            card(ui, theme, |ui| {
                title(ui, tr!(how_much_to_keep), theme);
                for kind in SavedKind::ALL {
                    ui.separator();
                    ui.push_id(kind, |ui| {
                        let growth = (now.amount(kind), in_a_year.amount(kind));
                        let shown =
                            self.render_kind(ui, kind, &usage, growth, &mut settings, theme);
                        action = action.take().or(shown);
                    });
                }
            });
            ui.add_space(10.0);
            card(ui, theme, |ui| {
                let folder = &usage.saved_folder;
                action = action.take().or(render_hosts_heading(ui, folder, theme));
                ui.separator();
                render_hosts(ui, &usage, (now, in_a_year), host_name, theme);
            });
        }
        self.usage = Some(usage);
        action
    }

    fn forecast(
        &mut self,
        usage: &StorageUse,
        settings: &StorageSettings<'_>,
    ) -> Vec<ForecastPoint> {
        let rules = settings.rules_of(&usage.saved_folder);
        let plan = StoragePlan {
            rules: self
                .proposed
                .map_or(rules, |(kind, keep)| rules.with(kind, keep)),
            pace: self.pace,
            most_scan_items: *settings.most_scan_items,
            includes_activity_history: *settings.includes_activity_history,
        };
        let known = self.forecast.take().filter(|known| known.plan == plan);
        let forecast = known.unwrap_or_else(|| Forecast {
            points: usage.forecast(&plan, now_ms()),
            plan,
        });
        self.forecast.insert(forecast).points.clone()
    }

    fn render_pace(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr!(if_you_scan)).size(12.0).color(theme.text));
            for pace in ScanPace::ALL {
                let label = match pace {
                    ScanPace::AsNow => tr!(scan_as_now),
                    ScanPace::Weekly => tr!(scan_weekly),
                    ScanPace::Daily => tr!(scan_daily),
                };
                let id = ui.scope_id().with(label);
                let is_chosen = self.pace == pace;
                if pill_button(ui, id, label, is_chosen, PillStyle::Subtle, theme).clicked() {
                    self.pace = pace;
                }
            }
        });
        ui.label(small(tr!(pace_hint), theme));
    }

    fn render_kind(
        &mut self,
        ui: &mut Ui,
        kind: SavedKind,
        usage: &StorageUse,
        (now, in_a_year): (u64, u64),
        settings: &mut StorageSettings<'_>,
        theme: &Theme,
    ) -> Option<StorageAction> {
        let mut action = None;
        let rules = settings.rules_of(&usage.saved_folder);
        let rule = rules.of(kind);
        let proposed = self.proposed.filter(|(of, _)| *of == kind);
        let mut keep = proposed.map_or(rule, |(_, keep)| keep);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    paint_dot(ui, color_of(kind, theme));
                    let name = RichText::new(label_of(kind)).size(13.0).strong();
                    ui.label(name.color(theme.text));
                });
                ui.label(small(&growth_text(now, in_a_year), theme));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                keep_menu(ui, kind, &mut keep);
            });
        });
        let is_detail_changed = match kind {
            SavedKind::DiskScan => {
                detail_row(ui, tr!(scan_detail), tr!(scan_detail_hint), theme, |ui| {
                    let items = egui::DragValue::new(settings.most_scan_items);
                    let items = items.range(5_000..=300_000).speed(1_000);
                    ui.add(items.suffix(tr!(items_suffix))).changed()
                })
            }
            SavedKind::Activity => detail_row(
                ui,
                tr!(recent_activity),
                tr!(recent_activity_hint),
                theme,
                |ui| toggle_switch(ui, settings.includes_activity_history, theme),
            ),
            SavedKind::ActivityHistory => {
                ui.label(small(tr!(activity_history_hint), theme));
                false
            }
            SavedKind::FreeSpace => {
                ui.label(small(tr!(free_space_history_hint), theme));
                false
            }
        };
        if is_detail_changed {
            action = Some(StorageAction::SettingsChanged);
        }

        if keep == rule {
            self.proposed = self.proposed.filter(|(of, _)| *of != kind);
            return action;
        }
        self.proposed = Some((kind, keep));
        let answer = match removal_text(usage, kind, keep) {
            None => Some(true),
            Some(details) => confirm_removal(ui, &details, kind, theme),
        };
        if answer.is_some() {
            self.proposed = None;
        }
        if answer == Some(true) {
            let folder = usage.saved_folder.clone();
            let rules = rules.with(kind, keep);
            settings.rules.insert(folder.clone(), rules);
            action = Some(StorageAction::RulesChanged(folder));
        }
        action
    }
}

fn render_total(ui: &mut Ui, now: &ForecastPoint, in_a_year: &ForecastPoint, theme: &Theme) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            title(ui, tr!(space_heft_uses), theme);
            ui.label(small(tr!(space_heft_uses_hint), theme));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            amount(ui, tr!(in_a_year), &about(in_a_year.total()), theme);
            amount(ui, tr!(used_now), &format_bytes(now.total()), theme);
        });
    });
}

fn amount(ui: &mut Ui, label: &str, bytes: &str, theme: &Theme) {
    let size = Vec2::new(AMOUNT_WIDTH, 38.0);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let text = |at, align, text: &str, size, color| {
        let font = FontId::proportional(size);
        ui.painter().text(at, align, text, font, color);
    };
    text(
        area.right_top(),
        Align2::RIGHT_TOP,
        label,
        11.5,
        theme.text_dim,
    );
    text(
        area.right_bottom(),
        Align2::RIGHT_BOTTOM,
        bytes,
        17.0,
        theme.text,
    );
}

fn render_chart(ui: &mut Ui, points: &[ForecastPoint], theme: &Theme) {
    ui.add_space(8.0);
    let size = Vec2::new(ui.available_width(), CHART_HEIGHT);
    let (area, response) = ui.allocate_exact_size(size, Sense::hover());
    let plot = Rect::from_min_max(
        area.min + Vec2::new(0.0, 16.0),
        area.max - Vec2::new(0.0, 18.0),
    );
    let painter = ui.painter().with_clip_rect(area.expand(2.0));
    let highest = points.iter().map(ForecastPoint::total).max().unwrap_or(0);
    let highest = highest.max(1);
    let last = points.len() - 1;
    let x = |index: usize| egui::lerp(plot.x_range(), index as f32 / last as f32);
    let y = |bytes: u64| egui::lerp(plot.bottom()..=plot.top(), bytes as f32 / highest as f32);

    let faint = Stroke::new(1.0_f32, theme.stroke);
    painter.hline(plot.x_range(), plot.top(), faint);
    painter.hline(plot.x_range(), plot.bottom(), faint);
    let note = |at: Pos2, align, text: &str| {
        painter.text(at, align, text, FontId::proportional(11.0), theme.text_dim);
    };
    note(plot.left_top(), Align2::LEFT_BOTTOM, &format_bytes(highest));
    let below = Vec2::new(0.0, 4.0);
    note(plot.left_bottom() + below, Align2::LEFT_TOP, tr!(today));
    let middle = plot.center_bottom() + below;
    note(middle, Align2::CENTER_TOP, tr!(in_six_months));
    note(
        plot.right_bottom() + below,
        Align2::RIGHT_TOP,
        tr!(in_a_year),
    );

    let mut below = vec![0; points.len()];
    for kind in SavedKind::ALL {
        let above: Vec<u64> = below
            .iter()
            .zip(points)
            .map(|(below, point)| below + point.amount(kind))
            .collect();
        let edge = |level: &[u64]| {
            let ends = level.iter().enumerate();
            ends.map(|(index, bytes)| pos2(x(index), y(*bytes)))
                .collect::<Vec<_>>()
        };
        if above != below {
            paint_band(&painter, &edge(&below), edge(&above), color_of(kind, theme));
        }
        below = above;
    }

    if let Some(pointer) = response.hover_pos() {
        let share = (pointer.x - plot.left()) / plot.width();
        let index = (share * last as f32).round().clamp(0.0, last as f32) as usize;
        let point = &points[index];
        painter.vline(
            x(index),
            plot.y_range(),
            Stroke::new(1.0_f32, theme.text_dim),
        );
        response.on_hover_ui_at_pointer(|ui| {
            ui.strong(date_text(point.at_ms / 1000));
            ui.label(about(point.total()));
            for kind in SavedKind::ALL.into_iter().rev() {
                ui.horizontal(|ui| {
                    paint_dot(ui, color_of(kind, theme));
                    let bytes = about(point.amount(kind));
                    ui.label(format!("{}  {bytes}", label_of(kind)));
                });
            }
        });
    }
}

fn paint_band(painter: &Painter, below: &[Pos2], above: Vec<Pos2>, color: Color32) {
    let mut mesh = Mesh::default();
    for (low, high) in below.iter().zip(&above) {
        mesh.colored_vertex(*high, with_alpha(color, 0.55));
        mesh.colored_vertex(*low, with_alpha(color, 0.55));
    }
    for first in (0..above.len() as u32 - 1).map(|index| index * 2) {
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 3, first + 2);
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(above, Stroke::new(2.0_f32, color)));
}

fn render_hosts_heading(ui: &mut Ui, folder: &Path, theme: &Theme) -> Option<StorageAction> {
    let folder = folder.to_string_lossy();
    let mut action = None;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            title(ui, tr!(data_by_host), theme);
            ui.label(small(tr!(data_by_host_hint), theme));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let id = ui.scope_id().with("open_folder");
            let label = tr!(open_scans_folder);
            let button = pill_button(ui, id, label, false, PillStyle::Subtle, theme);
            if button.on_hover_text(folder.as_ref()).clicked() {
                action = Some(StorageAction::OpenFolder(folder.clone().into_owned()));
            }
        });
    });
    action
}

fn render_hosts(
    ui: &mut Ui,
    usage: &StorageUse,
    (now, in_a_year): (&ForecastPoint, &ForecastPoint),
    host_name: impl Fn(&HostId) -> Option<String>,
    theme: &Theme,
) {
    let total = |amounts: &Amounts| amounts.iter().sum::<u64>();
    let mut hosts: Vec<_> = in_a_year.hosts.iter().collect();
    if hosts.is_empty() {
        ui.label(small(tr!(nothing_saved), theme));
        return;
    }
    hosts.sort_by_key(|(_, amounts)| std::cmp::Reverse(total(amounts)));
    let largest = hosts.iter().map(|(_, amounts)| total(amounts)).max();
    let largest = largest.unwrap_or(0).max(1);
    let saved_name = |id: &HostId| {
        let saved = usage.saved.iter().find(|item| item.meta.host_id == *id);
        saved.map(|item| item.meta.host_name.clone())
    };
    for (id, later) in hosts {
        let name = host_name(id).or_else(|| saved_name(id));
        let name = name.unwrap_or_else(|| id.to_string());
        let current = now.hosts.get(id).map_or(0, total);
        let size = Vec2::new(ui.available_width(), 24.0);
        let (row, response) = ui.allocate_exact_size(size, Sense::hover());
        let painter = ui.painter().with_clip_rect(row);
        let font = FontId::proportional(12.0);
        let name = heft_ui::truncate_text(&painter, &name, &font, HOST_NAME_WIDTH - 10.0);
        painter.text(
            row.left_center(),
            Align2::LEFT_CENTER,
            name,
            font.clone(),
            theme.text,
        );
        let growth = growth_text(current, total(later));
        painter.text(
            row.right_center(),
            Align2::RIGHT_CENTER,
            growth,
            font,
            theme.text_dim,
        );
        let bar = Rect::from_min_max(
            pos2(row.left() + HOST_NAME_WIDTH, row.center().y - 4.0),
            pos2(row.right() - HOST_AMOUNT_WIDTH, row.center().y + 4.0),
        );
        paint_parts(&painter, bar, later, largest, theme);
        let kinds = SavedKind::ALL
            .map(|kind| format!("{} {}", label_of(kind), about(later[kind as usize])));
        response.on_hover_text(format!("{}\n{}", tr!(in_a_year), kinds.join("\n")));
    }
}

fn paint_parts(painter: &Painter, bar: Rect, parts: &Amounts, largest: u64, theme: &Theme) {
    painter.rect_filled(bar, cr(4.0), theme.surface_hi);
    let mut left = bar.left();
    for kind in SavedKind::ALL {
        let width = bar.width() * parts[kind as usize] as f32 / largest as f32;
        let part = Rect::from_min_size(pos2(left, bar.top()), Vec2::new(width, bar.height()));
        let gap = if width > 4.0 { 1.0 } else { 0.0 };
        let part = part.shrink2(Vec2::new(gap, 0.0));
        painter.rect_filled(part, cr(3.0), color_of(kind, theme));
        left += width;
    }
}

fn detail_row(
    ui: &mut Ui,
    label: &str,
    hint: &str,
    theme: &Theme,
    control: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    ui.horizontal(|ui| {
        ui.label(small(label, theme)).on_hover_text(hint);
        control(ui)
    })
    .inner
}

fn removal_text(usage: &StorageUse, kind: SavedKind, keep: Keep) -> Option<String> {
    let day = |at_ms: i64| date_text(at_ms / 1000);
    if kind == SavedKind::FreeSpace {
        let from = now_ms() - keep.longest_age_ms()?;
        let mut hosts = usage.free_space.hosts.iter();
        let is_older = hosts.any(|host| host.oldest_ms < from);
        return is_older.then(|| format!(tr!(free_space_removal_fmt), day = day(from)));
    }
    if kind == SavedKind::ActivityHistory {
        let from = now_ms() - keep.longest_age_ms()?;
        let oldest = usage.activity_history.oldest_ms()?;
        let text = || format!(tr!(activity_history_removal_fmt), day = day(from));
        return (oldest < from).then(text);
    }
    let surplus = keep.surplus(usage.of(kind), now_ms());
    let times = surplus.iter().map(|item| item.meta.created_at_ms);
    let (first, last) = (times.clone().min()?, times.max()?);
    let bytes: u64 = surplus.iter().map(|item: &&Saved| item.bytes).sum();
    Some(format!(
        tr!(removal_fmt),
        count = surplus.len(),
        bytes = format_bytes(bytes),
        from = day(first),
        to = day(last)
    ))
}

fn confirm_removal(ui: &mut Ui, details: &str, kind: SavedKind, theme: &Theme) -> Option<bool> {
    let mut answer = None;
    ui.add_space(4.0);
    Frame::new()
        .fill(with_alpha(theme.danger, 0.12))
        .corner_radius(cr(6.0))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.label(RichText::new(details).size(12.0).color(theme.text));
            let hint = match kind {
                SavedKind::ActivityHistory | SavedKind::FreeSpace => {
                    tr!(free_space_removal_hint)
                }
                SavedKind::DiskScan | SavedKind::Activity => tr!(removal_hint),
            };
            ui.label(small(hint, theme));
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

fn keep_menu(ui: &mut Ui, kind: SavedKind, keep: &mut Keep) {
    ComboBox::from_id_salt("keep")
        .selected_text(keep_label(*keep))
        .width(160.0)
        .show_ui(ui, |ui| {
            for option in Keep::choices(kind) {
                let choice = ui.selectable_value(keep, *option, keep_label(*option));
                if *option == Keep::FewerWithAge {
                    choice.on_hover_text(tr!(keep_fewer_hint));
                }
            }
        });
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

fn label_of(kind: SavedKind) -> &'static str {
    match kind {
        SavedKind::DiskScan => tr!(disk_scans),
        SavedKind::Activity => tr!(activity_snapshots),
        SavedKind::ActivityHistory => tr!(activity_history),
        SavedKind::FreeSpace => tr!(free_space_history),
    }
}

fn color_of(kind: SavedKind, theme: &Theme) -> Color32 {
    match kind {
        SavedKind::DiskScan => theme.accent,
        SavedKind::Activity => theme.warn,
        SavedKind::ActivityHistory => theme.accent2,
        SavedKind::FreeSpace => theme.ok,
    }
}

fn growth_text(now: u64, in_a_year: u64) -> String {
    let now = format_bytes(now);
    format!(tr!(growth_fmt), now = now, later = about(in_a_year))
}

fn about(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    let step = match bytes {
        0..MIB => 1,
        MIB..=0x63F_FFFF => MIB,
        _ => 10 * MIB,
    };
    let rounded = format_bytes((bytes + step / 2) / step * step);
    rounded.replace(".00 ", " ").replace(".0 ", " ")
}

fn title(ui: &mut Ui, text: &str, theme: &Theme) {
    ui.label(RichText::new(text).size(14.0).strong().color(theme.text));
}

fn small(text: &str, theme: &Theme) -> RichText {
    RichText::new(text).size(11.5).color(theme.text_dim)
}

fn paint_dot(ui: &mut Ui, color: Color32) {
    let (dot, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
    ui.painter().circle_filled(dot.center(), 4.0, color);
}

fn now_ms() -> i64 {
    chrono::Local::now().timestamp_millis()
}

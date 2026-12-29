use crate::state::{CleanupSubTab, HostRuntimeState, PaneState};
use crate::views::path_menu::Removal;
use egui::{self, Align, Color32, Label, Layout, Rect, Response, RichText, Ui, Vec2};
use heft_core::cleanable::CleanableFinding;
use heft_core::dupes::DuplicateGroup;
use heft_core::format::{collapse_home, format_bytes};
use heft_core::safety::SafetyVerdict;
use heft_ui::tr;
use heft_ui::{PillStyle, Theme, action_text, badge, card, pill_button, with_alpha};
use std::collections::BTreeMap;

const ROW_HEIGHT: f32 = 20.0;
const HEADER_HEIGHT: f32 = 26.0;
const GROUP_INDENT: f32 = 12.0;

pub enum CleanupAction {
    None,
    Collect(Vec<(String, u64)>),
    StartDupeScan { path: String, min_size: u64 },
}

pub struct CleanupView<'a> {
    pub host: &'a HostRuntimeState,
    pub folder: &'a str,
    pub home: &'a str,
    pub is_local: bool,
    pub duplicate_min_size: u64,
    pub refuse: &'a dyn Fn(&str) -> Option<String>,
}

impl CleanupView<'_> {
    fn path_row(
        &self,
        ui: &mut Ui,
        indent: f32,
        path: &str,
        color: Color32,
        theme: &Theme,
        trailing: impl FnOnce(&mut Ui),
    ) {
        let size = Vec2::new(ui.available_width(), ROW_HEIGHT);
        if !ui.is_rect_visible(Rect::from_min_size(ui.cursor().min, size)) {
            ui.allocate_space(size);
            return;
        }
        ui.horizontal(|ui| {
            ui.set_min_height(ROW_HEIGHT);
            ui.add_space(indent);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                trailing(ui);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let shown = collapse_home(path, self.home);
                    let (folder, name) = shown.rsplit_once('/').unwrap_or(("", &shown));
                    for (text, color) in [(name, color), (folder, theme.text_dim)] {
                        let label = Label::new(RichText::new(text).size(12.0).color(color));
                        ui.add(label.truncate().show_tooltip_when_elided(false))
                            .on_hover_text(path);
                    }
                });
            });
        });
    }

    fn collect_button(
        &self,
        ui: &mut Ui,
        items: impl Iterator<Item = (String, u64)> + Clone,
        button: impl FnOnce(&mut Ui) -> Response,
    ) -> Option<CleanupAction> {
        let removal = Removal::new(self.is_local && items.clone().next().is_some(), || {
            let mut reasons = items.clone().map(|(path, _)| (self.refuse)(&path));
            let first = reasons.next()??;
            reasons.all(|reason| reason.is_some()).then_some(first)
        });
        let is_chosen = removal != Removal::Absent && removal.show(ui, button);
        is_chosen.then(|| CleanupAction::Collect(items.collect()))
    }
}

#[derive(Default)]
struct Category<'a> {
    items: Vec<&'a CleanableFinding>,
    bytes: u64,
    safe_bytes: u64,
}

fn summary_row(ui: &mut Ui, text: &str, color: Color32, trailing: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(HEADER_HEIGHT);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            trailing(ui);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let text = RichText::new(text).size(13.0).strong();
                ui.add(Label::new(text.color(color)).truncate());
            });
        });
    });
}

fn size_label(ui: &mut Ui, bytes: u64, theme: &Theme) {
    let size = RichText::new(format_bytes(bytes)).size(12.0).monospace();
    ui.label(size.color(theme.text));
}

fn safe_items<'a>(
    items: impl Iterator<Item = &'a CleanableFinding> + Clone,
) -> impl Iterator<Item = (String, u64)> + Clone {
    let safe = items.filter(|item| item.safety == SafetyVerdict::Safe);
    safe.map(|item| (item.path.clone(), item.bytes))
}

fn later_copies(groups: &[DuplicateGroup]) -> impl Iterator<Item = (String, u64)> + Clone {
    groups.iter().flat_map(|group| {
        let later = group.paths.iter().skip(1);
        later.map(|path| (path.clone(), group.file_size))
    })
}

pub fn render_cleanup_view(
    ui: &mut Ui,
    pane: &mut PaneState,
    view: &CleanupView<'_>,
    theme: &Theme,
) -> CleanupAction {
    let CleanupView { host, folder, .. } = *view;
    let mut action = CleanupAction::None;

    ui.horizontal_wrapped(|ui| {
        for (tab, label) in [
            (CleanupSubTab::Cleanables, tr!(cleanable_caches_builds)),
            (CleanupSubTab::Duplicates, tr!(duplicate_files)),
            (CleanupSubTab::LargeFiles, tr!(large_files)),
        ] {
            if pill_button(
                ui,
                ui.scope_id().with(("cleanup_tab", label)),
                label,
                pane.cleanup_tab == tab,
                PillStyle::Subtle,
                theme,
            )
            .clicked()
            {
                pane.cleanup_tab = tab;
            }
        }
    });

    if !view.is_local {
        let note = RichText::new(tr!(action_remote_removal_disabled)).size(12.0);
        ui.label(note.color(theme.text_dim));
    }
    ui.add_space(8.0);

    match pane.cleanup_tab {
        CleanupSubTab::Cleanables => {
            if host.scan.cleanables().is_empty() {
                card(ui, theme, |ui| {
                    let text = if host.scan.live_disk().is_some() {
                        tr!(no_cleanables_found)
                    } else {
                        tr!(no_cleanables_detected_yet_run_a_disk_scan)
                    };
                    ui.label(RichText::new(text).color(theme.text_dim));
                });
                return action;
            }

            let findings = host.scan.cleanables();
            let mut by_cat: BTreeMap<&str, Category<'_>> = BTreeMap::new();
            for item in findings {
                let group = by_cat.entry(&item.category).or_default();
                group.items.push(item);
                group.bytes += item.bytes;
                if item.safety == SafetyVerdict::Safe {
                    group.safe_bytes += item.bytes;
                }
            }

            let mut groups: Vec<_> = by_cat.into_iter().collect();
            groups.sort_by_key(|(_, group)| std::cmp::Reverse((group.safe_bytes, group.bytes)));
            let total: u64 = groups.iter().map(|(_, group)| group.bytes).sum();
            let safe_bytes: u64 = groups.iter().map(|(_, group)| group.safe_bytes).sum();
            let summary = format!(
                tr!(cleanable_locations_potentially_reclaimable_fmt),
                findings.len(),
                format_bytes(total)
            );
            summary_row(ui, &summary, theme.accent, |ui| {
                let id = ui.scope_id().with("collect_all_safe");
                let label = format!(tr!(collect_all_safe_fmt), format_bytes(safe_bytes));
                let safe = safe_items(findings.iter());
                let chosen = view.collect_button(ui, safe, |ui| {
                    pill_button(ui, id, &label, false, PillStyle::Primary, theme)
                });
                action = chosen.unwrap_or(CleanupAction::None);
            });

            ui.add_space(6.0);

            card(ui, theme, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("cleanables_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (cat, group) in groups {
                            let name = format!(
                                "{cat} ({}) · {}",
                                group.items.len(),
                                format_bytes(group.bytes)
                            );
                            summary_row(ui, &name, theme.text, |ui| {
                                if group.safe_bytes == safe_bytes {
                                    return;
                                }
                                let label =
                                    format!(tr!(collect_safe_fmt), format_bytes(group.safe_bytes));
                                let safe = safe_items(group.items.iter().copied());
                                let button = |ui: &mut Ui| ui.small_button(label);
                                if let Some(chosen) = view.collect_button(ui, safe, button) {
                                    action = chosen;
                                }
                            });
                            for item in group.items {
                                view.path_row(
                                    ui,
                                    GROUP_INDENT,
                                    &item.path,
                                    theme.text,
                                    theme,
                                    |ui| {
                                        let item_only =
                                            std::iter::once((item.path.clone(), item.bytes));
                                        let button = |ui: &mut Ui| ui.small_button(tr!(collect));
                                        if let Some(chosen) =
                                            view.collect_button(ui, item_only, button)
                                        {
                                            action = chosen;
                                        }
                                        size_label(ui, item.bytes, theme);
                                        if let Some(reason) = action_text::safety(&item.safety) {
                                            let label = if item.safety.is_protected() {
                                                tr!(protected)
                                            } else {
                                                tr!(caution)
                                            };
                                            let fill = with_alpha(theme.warn, 0.2);
                                            badge(ui, label, fill, theme.warn)
                                                .on_hover_text(reason);
                                        }
                                    },
                                );
                            }
                            ui.separator();
                        }
                    });
            });
        }
        CleanupSubTab::Duplicates => {
            ui.horizontal(|ui| {
                if host.dupe_scanning {
                    ui.spinner();
                    ui.label(tr!(running_3_stage_xxhash3_duplicate_scan));
                } else if pill_button(
                    ui,
                    ui.scope_id().with("run_dupes_btn"),
                    &format!(
                        tr!(scan_for_duplicates_fmt),
                        size = format_bytes(view.duplicate_min_size)
                    ),
                    false,
                    PillStyle::Primary,
                    theme,
                )
                .clicked()
                {
                    action = CleanupAction::StartDupeScan {
                        path: folder.to_owned(),
                        min_size: view.duplicate_min_size,
                    };
                }
            });

            ui.add_space(6.0);

            if let Some(ref report) = host.dupes {
                let summary = format!(
                    tr!(scanned_files_duplicate_groups_wasted_fmt),
                    wasted = format_bytes(report.total_wasted_bytes),
                    groups = report.groups.len(),
                    files = report.files_scanned,
                    min_size = format_bytes(report.min_size)
                );
                summary_row(ui, &summary, theme.accent, |ui| {
                    if report.groups.len() < 2 {
                        return;
                    }
                    let id = ui.scope_id().with("keep_first_all");
                    let label = tr!(keep_first_collect_all_copies);
                    let copies = later_copies(&report.groups);
                    if let Some(chosen) = view.collect_button(ui, copies, |ui| {
                        pill_button(ui, id, label, false, PillStyle::Subtle, theme)
                    }) {
                        action = chosen;
                    }
                });

                ui.add_space(6.0);
                card(ui, theme, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("dupes_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for g in report.groups.iter().take(100) {
                                ui.horizontal(|ui| {
                                    badge(
                                        ui,
                                        &format!(tr!(copies_fmt), g.paths.len()),
                                        with_alpha(theme.accent2, 0.24),
                                        theme.text,
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            tr!(each_wasted_fmt),
                                            format_bytes(g.file_size),
                                            format_bytes(g.wasted_bytes)
                                        ))
                                        .size(12.0)
                                        .strong()
                                        .color(theme.warn),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let label = tr!(keep_first_collect_copies);
                                            let copies = later_copies(std::slice::from_ref(g));
                                            let button = |ui: &mut Ui| ui.small_button(label);
                                            if let Some(chosen) =
                                                view.collect_button(ui, copies, button)
                                            {
                                                action = chosen;
                                            }
                                        },
                                    );
                                });
                                for (idx, p) in g.paths.iter().enumerate() {
                                    let is_kept = idx == 0;
                                    let color = if is_kept { theme.ok } else { theme.text };
                                    view.path_row(ui, GROUP_INDENT, p, color, theme, |ui| {
                                        if is_kept {
                                            let fill = with_alpha(theme.ok, 0.16);
                                            badge(ui, tr!(keep), fill, theme.ok);
                                        }
                                    });
                                }
                                ui.separator();
                            }
                        });
                });
            }
        }
        CleanupSubTab::LargeFiles => {
            let Some(tree) = host.scan.live_disk() else {
                card(ui, theme, |ui| {
                    ui.label(
                        RichText::new(tr!(run_a_disk_scan_first_to_list_the)).color(theme.text_dim),
                    );
                });
                return action;
            };
            let large = pane.large_files.of(tree);
            card(ui, theme, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("large_files_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, ROW_HEIGHT, large.len(), |ui, range| {
                        for (_, path, bytes) in &large[range] {
                            view.path_row(ui, 0.0, path, theme.text, theme, |ui| {
                                let file_only = std::iter::once((path.clone(), *bytes));
                                let button = |ui: &mut Ui| ui.small_button(tr!(collect));
                                if let Some(chosen) = view.collect_button(ui, file_only, button) {
                                    action = chosen;
                                }
                                size_label(ui, *bytes, theme);
                            });
                        }
                    });
            });
        }
    }

    action
}

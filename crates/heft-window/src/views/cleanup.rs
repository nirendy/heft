use crate::state::{CleanupSubTab, HostRuntimeState, PaneState};
use egui::{self, RichText, Ui};
use heft_core::cleanable::CleanableFinding;
use heft_core::format::format_bytes;
use heft_core::safety::SafetyVerdict;
use heft_ui::tr;
use heft_ui::{PillStyle, Theme, action_text, badge, card, pill_button, with_alpha};
use std::collections::BTreeMap;

pub enum CleanupAction {
    None,
    CollectItem { path: String, bytes: u64 },
    CollectMany(Vec<(String, u64)>),
    StartDupeScan { path: String, min_size: u64 },
}

#[derive(Default)]
struct Category<'a> {
    items: Vec<&'a CleanableFinding>,
    bytes: u64,
    safe_bytes: u64,
}

fn stage_safe<'a>(items: impl Iterator<Item = &'a CleanableFinding>) -> CleanupAction {
    CleanupAction::CollectMany(
        items
            .filter(|item| item.safety == SafetyVerdict::Safe)
            .map(|item| (item.path.clone(), item.bytes))
            .collect(),
    )
}

fn collect_row(
    ui: &mut Ui,
    path: &str,
    bytes: u64,
    safety: Option<&SafetyVerdict>,
    theme: &Theme,
) -> bool {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let protected = safety.is_some_and(SafetyVerdict::is_protected);
            let collect = !protected && ui.small_button(tr!(collect)).clicked();
            ui.label(
                RichText::new(format_bytes(bytes))
                    .size(12.0)
                    .strong()
                    .color(theme.accent),
            );
            if let Some(reason) = safety.and_then(action_text::safety) {
                let label = if protected {
                    tr!(protected)
                } else {
                    tr!(caution)
                };
                badge(ui, label, with_alpha(theme.warn, 0.2), theme.warn).on_hover_text(reason);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(RichText::new(path).size(12.0).color(theme.text)).truncate(),
                )
                .on_hover_text(path);
            });
            collect
        })
        .inner
    })
    .inner
}

pub fn render_cleanup_view(
    ui: &mut Ui,
    pane: &mut PaneState,
    host: &HostRuntimeState,
    folder: &str,
    theme: &Theme,
) -> CleanupAction {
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

    ui.add_space(8.0);

    match pane.cleanup_tab {
        CleanupSubTab::Cleanables => {
            if host.scan.cleanables().is_empty() {
                card(ui, theme, |ui| {
                    ui.label(
                        RichText::new(tr!(no_cleanables_detected_yet_run_a_disk_scan))
                            .color(theme.text_dim),
                    );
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
            let safe: u64 = groups.iter().map(|(_, group)| group.safe_bytes).sum();
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        tr!(cleanable_locations_potentially_reclaimable_fmt),
                        findings.len(),
                        format_bytes(total)
                    ))
                    .size(13.0)
                    .strong()
                    .color(theme.accent),
                );
                if safe > 0
                    && pill_button(
                        ui,
                        ui.scope_id().with("stage_all_safe_cleanables"),
                        &format!(tr!(stage_all_safe_fmt), format_bytes(safe)),
                        false,
                        PillStyle::Primary,
                        theme,
                    )
                    .clicked()
                {
                    action = stage_safe(findings.iter());
                }
            });

            ui.add_space(6.0);

            card(ui, theme, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("cleanables_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (cat, group) in groups {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{cat} ({}) · {}",
                                        group.items.len(),
                                        format_bytes(group.bytes)
                                    ))
                                    .size(13.0)
                                    .strong()
                                    .color(theme.text),
                                );
                                if group.safe_bytes > 0
                                    && group.safe_bytes < safe
                                    && ui
                                        .small_button(format!(
                                            tr!(stage_safe_fmt),
                                            format_bytes(group.safe_bytes)
                                        ))
                                        .clicked()
                                {
                                    action = stage_safe(group.items.iter().copied());
                                }
                            });
                            for item in group.items {
                                if collect_row(
                                    ui,
                                    &item.path,
                                    item.bytes,
                                    Some(&item.safety),
                                    theme,
                                ) {
                                    action = CleanupAction::CollectItem {
                                        path: item.path.clone(),
                                        bytes: item.bytes,
                                    };
                                }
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
                    tr!(scan_for_duplicates_64_kib),
                    false,
                    PillStyle::Primary,
                    theme,
                )
                .clicked()
                {
                    action = CleanupAction::StartDupeScan {
                        path: folder.to_owned(),
                        min_size: 64 * 1024,
                    };
                }
            });

            ui.add_space(6.0);

            if let Some(ref report) = host.dupes {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            tr!(scanned_files_duplicate_groups_wasted_fmt),
                            report.files_scanned,
                            report.groups.len(),
                            format_bytes(report.total_wasted_bytes)
                        ))
                        .size(12.5)
                        .strong()
                        .color(theme.accent),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !report.groups.is_empty()
                            && pill_button(
                                ui,
                                ui.scope_id().with("keep_first_all"),
                                tr!(keep_first_stage_all_copies),
                                false,
                                PillStyle::Subtle,
                                theme,
                            )
                            .clicked()
                        {
                            let mut batch = Vec::new();
                            for g in &report.groups {
                                for p in g.paths.iter().skip(1) {
                                    batch.push((p.clone(), g.file_size));
                                }
                            }
                            action = CleanupAction::CollectMany(batch);
                        }
                    });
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
                                            if ui.small_button(tr!(keep_1st_stage_rest)).clicked() {
                                                let batch: Vec<(String, u64)> = g
                                                    .paths
                                                    .iter()
                                                    .skip(1)
                                                    .map(|p| (p.clone(), g.file_size))
                                                    .collect();
                                                action = CleanupAction::CollectMany(batch);
                                            }
                                        },
                                    );
                                });
                                for (idx, p) in g.paths.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.add_space(12.0);
                                        if idx == 0 {
                                            heft_ui::badge(
                                                ui,
                                                tr!(keep),
                                                heft_ui::with_alpha(theme.ok, 0.16),
                                                theme.ok,
                                            );
                                        }
                                        ui.label(RichText::new(p).size(11.5).color(if idx == 0 {
                                            theme.ok
                                        } else {
                                            theme.text_dim
                                        }));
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
            let large = tree.largest_files(100);
            card(ui, theme, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("large_files_scroll")
                    .auto_shrink([false, false])
                    .show_rows(ui, 26.0, large.len(), |ui, range| {
                        for idx in range {
                            let (_, ref path, bytes) = large[idx];
                            if collect_row(ui, path, bytes, None, theme) {
                                action = CleanupAction::CollectItem {
                                    path: path.clone(),
                                    bytes,
                                };
                            }
                        }
                    });
            });
        }
    }

    action
}

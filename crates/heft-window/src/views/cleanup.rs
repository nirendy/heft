use crate::state::{CleanupSubTab, HostRuntimeState, PaneState};
use egui::{self, RichText, Ui};
use heft_core::format::format_bytes;
use heft_core::safety::SafetyVerdict;
use heft_ui::tr;
use heft_ui::{PillStyle, Theme, action_text, badge, card, note_label, pill_button, with_alpha};
use std::collections::BTreeMap;

pub enum CleanupAction {
    None,
    CollectItem { path: String, bytes: u64 },
    CollectMany(Vec<(String, u64)>),
    StartDupeScan { path: String, min_size: u64 },
}

pub fn render_cleanup_view(
    ui: &mut Ui,
    pane: &mut PaneState,
    host: &HostRuntimeState,
    folder: &str,
    theme: &Theme,
) -> CleanupAction {
    let mut action = CleanupAction::None;

    ui.horizontal(|ui| {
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

            let total_reclaimable: u64 = host.scan.cleanables().iter().map(|c| c.bytes).sum();
            let mut by_cat: BTreeMap<&str, Vec<_>> = BTreeMap::new();
            for item in host.scan.cleanables() {
                by_cat.entry(item.category.as_str()).or_default().push(item);
            }

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        tr!(cleanable_locations_potentially_reclaimable_fmt),
                        host.scan.cleanables().len(),
                        format_bytes(total_reclaimable)
                    ))
                    .size(13.0)
                    .strong()
                    .color(theme.accent),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if pill_button(
                        ui,
                        ui.scope_id().with("stage_all_safe_cleanables"),
                        tr!(stage_all_safe),
                        false,
                        PillStyle::Primary,
                        theme,
                    )
                    .clicked()
                    {
                        let safe_items: Vec<(String, u64)> = host
                            .scan
                            .cleanables()
                            .iter()
                            .filter(|c| c.safety == SafetyVerdict::Safe)
                            .map(|c| (c.path.clone(), c.bytes))
                            .collect();
                        action = CleanupAction::CollectMany(safe_items);
                    }
                });
            });

            ui.add_space(6.0);

            card(ui, theme, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("cleanables_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (cat, items) in by_cat {
                            let cat_bytes: u64 = items.iter().map(|i| i.bytes).sum();
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{cat} ({}) · {}",
                                        items.len(),
                                        format_bytes(cat_bytes)
                                    ))
                                    .size(13.0)
                                    .strong()
                                    .color(theme.text),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button(tr!(stage_category)).clicked() {
                                            let batch: Vec<(String, u64)> = items
                                                .iter()
                                                .filter(|i| i.safety == SafetyVerdict::Safe)
                                                .map(|i| (i.path.clone(), i.bytes))
                                                .collect();
                                            action = CleanupAction::CollectMany(batch);
                                        }
                                    },
                                );
                            });
                            for item in items {
                                ui.horizontal(|ui| {
                                    ui.add_space(12.0);
                                    ui.label(
                                        RichText::new(&item.path).size(11.5).color(theme.text_dim),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if !item.safety.is_protected()
                                                && ui.small_button(tr!(collect)).clicked()
                                            {
                                                action = CleanupAction::CollectItem {
                                                    path: item.path.clone(),
                                                    bytes: item.bytes,
                                                };
                                            }
                                            ui.label(
                                                RichText::new(format_bytes(item.bytes))
                                                    .size(12.0)
                                                    .color(theme.warn),
                                            );
                                            if let Some(reason) = action_text::safety(&item.safety)
                                            {
                                                badge(
                                                    ui,
                                                    tr!(caution),
                                                    with_alpha(theme.warn, 0.2),
                                                    theme.warn,
                                                )
                                                .on_hover_text(reason);
                                            }
                                        },
                                    );
                                });
                                for text in item.notes.values() {
                                    ui.horizontal(|ui| {
                                        ui.add_space(12.0);
                                        note_label(ui, text, theme);
                                    });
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
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(path).size(12.0).color(theme.text));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button(tr!(collect)).clicked() {
                                            action = CleanupAction::CollectItem {
                                                path: path.clone(),
                                                bytes,
                                            };
                                        }
                                        ui.label(
                                            RichText::new(format_bytes(bytes))
                                                .size(12.0)
                                                .strong()
                                                .color(theme.accent),
                                        );
                                    },
                                );
                            });
                        }
                    });
            });
        }
    }

    action
}

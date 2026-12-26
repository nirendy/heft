use super::lens_bar::{LensBar, LensBarAction};
use super::lenses::render_lenses_studio;
use crate::state::{HostRuntimeState, LensStudioState};
use egui::{Event, Key, Vec2};
use heft_core::Resource;
use heft_lenses::{LensEngine, starter_config};
use heft_remote::HostProfile;
use heft_ui::tr;

fn text_rects<'a>(
    output: &'a egui::FullOutput,
    label: &'a str,
) -> impl Iterator<Item = egui::Rect> + 'a {
    output.shapes.iter().filter_map(move |s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == label => {
            let rect = t.galley.rect.translate(t.pos.to_vec2());
            assert!(
                s.clip_rect.expand(1.0).contains_rect(rect),
                "{label}: {rect:?} / {:?}",
                s.clip_rect
            );
            Some(rect)
        }
        _ => None,
    })
}

fn text_rect(output: &egui::FullOutput, label: &str) -> egui::Rect {
    text_rects(output, label)
        .next()
        .unwrap_or_else(|| panic!("{label}"))
}

#[test]
fn long_rules_leave_the_tester_visible() {
    let ctx = egui::Context::default();
    let theme = heft_ui::theme_for(Default::default());
    heft_ui::configure_fonts(&ctx);
    heft_ui::apply_theme(&ctx, &theme);
    let mut cfg = starter_config("/example");
    let path = format!("~/review/{}", "folder".repeat(16));
    let pattern = format!("{path}/**");
    let material = cfg
        .dimensions
        .iter_mut()
        .find(|d| d.dimension == "Material")
        .unwrap();
    material.marks.insert("A".into(), vec![pattern.clone()]);
    let engine = LensEngine::new(cfg.clone()).unwrap();
    let host = HostRuntimeState::new(HostProfile::local());
    let mut studio = LensStudioState {
        test_path_input: format!("{path}/file"),
        ..Default::default()
    };

    for width in [840.0, 720.0, 1040.0, 660.0] {
        let mut previous = None;
        for name in ["Care", "Material"] {
            studio.selected_dim_idx = cfg
                .dimensions
                .iter()
                .position(|d| d.dimension == name)
                .unwrap();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(width, 700.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                render_lenses_studio(ui, &mut studio, &mut cfg, &engine, &host, &theme);
            });
            output.textures_delta.clear();
            let bounds = |label| text_rect(&output, label);
            let audit = bounds(tr!(coverage_audit_rule_tester));
            if name == "Care" {
                previous = Some(audit);
            } else {
                assert!(audit.min.distance(previous.unwrap().min) < 0.5);
                assert!(audit.max.distance(previous.unwrap().max) < 0.5);
            }
            assert!(audit.right() <= width, "{name} / {width}: {audit:?}");
            let mut paths = text_rects(&output, &pattern);
            if name == "Material" {
                let rule = paths.next().unwrap();
                assert!(rule.right() < audit.left());
                assert!(rule.height() > 15.0);
            }
            let result = paths.next().unwrap();
            assert!(result.left() >= audit.left() && result.right() <= width);
        }
    }
}

fn click(pos: egui::Pos2) -> Vec<Event> {
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    vec![Event::PointerMoved(pos), button(true), button(false)]
}

#[test]
fn saved_view_name_keeps_keyboard_focus_until_save() {
    let ctx = egui::Context::default();
    let theme = heft_ui::theme_for(Default::default());
    let lenses = starter_config("/example");
    let mut route = lenses.views[0].route.clone();
    let mut name = String::new();
    let mut frame = |events| {
        let mut action = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(840.0, 700.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                action = LensBar {
                    lenses: &lenses,
                    resource: Resource::Disk,
                    resource_name: "Disk",
                    saved_view: None,
                    view_name: &mut name,
                }
                .show(ui, &mut route, &theme, |_| {});
            },
        );
        output.textures_delta.clear();
        (output, action)
    };
    let menu = text_rect(&frame(vec![]).0, tr!(saved_views));
    frame(click(menu.center()));
    let field = text_rect(&frame(vec![]).0, tr!(view_name));
    frame(click(field.center()));
    frame(vec![]);
    assert!(ctx.egui_wants_keyboard_input());
    let (typed, _) = frame(vec![
        Event::Key {
            key: Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        },
        Event::Text("cleanup-review".into()),
    ]);
    let save = text_rect(&typed, tr!(save_view));
    let (_, action) = frame(click(save.center()));
    assert!(matches!(action, Some(LensBarAction::SaveView(s)) if s == "cleanup-review"));
    assert!(!egui::Popup::is_any_open(&ctx));
}

#[test]
fn scan_controls_keep_current_scope_with_selected_child() {
    use super::browse::{BrowseAction, scan_controls};
    let ctx = egui::Context::default();
    let mut browse = crate::browse::BrowseState::new("/".into());
    browse.select_only("/Users");
    let mut frame = |events| {
        let mut action = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(740.0, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| action = scan_controls(ui, &mut browse, false, true),
        );
        output.textures_delta.clear();
        (output, action)
    };
    let layout = frame(vec![]).0;
    let mut press = |label| frame(click(text_rect(&layout, label).center())).1;
    assert!(matches!(press(tr!(scan_this_folder)),Some(BrowseAction::Scan(path)) if path == "/"));
    assert!(matches!(
        press(tr!(choose_scan)),
        Some(BrowseAction::ChooseScan)
    ));
    assert!(matches!(
        press(tr!(scan_history)),
        Some(BrowseAction::ScanHistory)
    ));
    assert!(matches!(press(tr!(fresh_disk)),Some(BrowseAction::Scan(path)) if path == "/"));
}

#[test]
fn file_commands_stay_in_place_when_the_selection_changes() {
    use super::browse::{BrowseAction, file_controls};
    use super::path_menu::PathCommand;
    let ctx = egui::Context::default();
    let frame = |events| {
        let browse = crate::browse::BrowseState::new("/work".into());
        let mut action = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(740.0, 400.0),
                )),
                events,
                ..Default::default()
            },
            |ui| action = file_controls(ui, &browse),
        );
        output.textures_delta.clear();
        (output, action)
    };
    let layout = frame(vec![]).0;
    let press = |label| frame(click(text_rect(&layout, label).center())).1;
    assert!(matches!(
        press(tr!(new_folder)),
        Some(BrowseAction::Command(PathCommand::NewFolder))
    ));
    for needs_selection in [tr!(rename_item), tr!(copy_to), tr!(move_to)] {
        assert!(press(needs_selection).is_none());
    }
}

#[test]
fn allocation_labels_distinguish_volume_and_cleanup_estimates() {
    assert_eq!(tr!(size), "Allocated");
    for term in ["APFS", "clones", "Snapshots", "links", "freed"] {
        assert!(tr!(allocation_caution).contains(term));
    }
    assert!(tr!(scan_accounting).contains("allocated"));
    assert!(tr!(scan_accounting).contains("available"));
    assert!(tr!(dupe_metric).contains("logical"));
    assert!(!tr!(cleanable_locations_potentially_reclaimable_fmt).contains("reclaimable"));
}

#[test]
fn item_dates_optional_columns_precede_lenses() {
    use super::browse::columns;
    use crate::dates::DateColumn;
    let lenses = ["Material".to_owned()];
    let dates = DateColumn::ALL.into_iter().collect();
    let visible = columns(&lenses, &dates);
    assert_eq!(visible[2].title, tr!(last_changed));
    assert_eq!(visible[3].title, tr!(date_created));
    assert_eq!(visible[4].title, tr!(last_accessed));
    assert_eq!(visible[5].title, "Material");
    assert_eq!(columns(&lenses, &Default::default()).len(), 3);
}

#[test]
fn item_dates_browse_menu_and_selected_folder_use_listing_metadata() {
    use super::browse::{BrowseAction, BrowseView, render_browse};
    use crate::browse::{BrowseSource, BrowseState};
    use crate::dates::DateColumn;
    use crate::state::{DiskViewMode, PaneState};
    use heft_application::{BrowseItem, BrowseReply, BrowseRow, RowSource};
    use heft_core::listing::{Entry, EntryKind};
    use std::sync::Arc;
    let ctx = egui::Context::default();
    let theme = heft_ui::theme_for(Default::default());
    let host = HostRuntimeState::new(HostProfile::local());
    let mut pane = PaneState::new(&host.profile);
    pane.disk_view_mode = DiskViewMode::List;
    let lenses = Arc::new(LensEngine::new(starter_config("/fixtures")).unwrap());
    let mut browse = BrowseState::new("/fixtures".into());
    let source = BrowseSource {
        sizes: None,
        lenses: &lenses,
        is_saved: false,
        knows_home: true,
    };
    let request = browse
        .next_request(&host.profile.id, &pane.route, &source)
        .unwrap();
    let entry = Entry {
        path: "/fixtures/one".into(),
        name: "one".into(),
        kind: EntryKind::Folder,
        modified: 1_600_000_000,
        created: None,
        accessed: None,
        identity: None,
        bytes: 0,
    };
    let chart = browse.chart().0.as_ref().clone();
    browse.receive(
        request.ticket,
        Ok(BrowseReply {
            folder: "/fixtures".into(),
            source: RowSource::Live,
            matched_bytes: None,
            rows: vec![BrowseRow::Item(BrowseItem {
                entry: entry.clone(),
                bytes: None,
                marks: Default::default(),
            })],
            chart,
        }),
    );
    browse.select_only(&entry.path);
    let dates = [DateColumn::Modified].into_iter().collect();
    let mut name = String::new();
    let mut frame = |events| {
        let mut action = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(940.0, 680.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let view = BrowseView {
                    host: &host,
                    lenses: lenses.config(),
                    sizes: None,
                    places: &[],
                    show_volumes: true,
                    date_columns: &dates,
                    view_name: &mut name,
                    version_rule: None,
                    is_local: true,
                    listens: true,
                };
                action = render_browse(ui, &mut browse, &mut pane, view, &theme);
            },
        );
        output.textures_delta.clear();
        (output, action)
    };
    frame(vec![]);
    let layout = frame(vec![]).0;
    text_rect(&layout, tr!(last_changed));
    text_rect(
        &layout,
        &crate::dates::date_text(Some(entry.modified), false),
    );
    let details = text_rect(&layout, tr!(item_dates));
    assert!(
        matches!(frame(click(details.center())).1,Some(BrowseAction::ItemDates(item,RowSource::Live)) if item==entry)
    );
    let menu = text_rect(&layout, tr!(lens_columns));
    frame(click(menu.center()));
    let opened = frame(vec![]).0;
    let accessed = text_rect(&opened, tr!(last_accessed));
    assert!(matches!(
        frame(click(accessed.center())).1,
        Some(BrowseAction::DateColumn(DateColumn::Accessed, true))
    ));
}

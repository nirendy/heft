use super::{PopupAction, PopupInput};
use crate::{compact_rate, main_volume};
use egui::{
    CursorIcon, FontId, Popup, PopupCloseBehavior, Rect, RichText, Role, Sense, Ui, Vec2,
    WidgetInfo,
};
use heft_core::Resource;
use heft_core::resources::{DiskVolumeInfo, TelemetrySnapshot};
use heft_ui::meters::rule_editor;
use heft_ui::{IconKind, Theme, cr, icon_button, paint_icon, semibold, tr, truncate_text};

pub(super) const BUTTON: f32 = 24.0;
const BUTTON_COUNT: f32 = 3.0;
const TAB_HEIGHT: f32 = 28.0;

fn icon_of(meter: Resource) -> IconKind {
    match meter {
        Resource::Cpu => IconKind::Cpu,
        Resource::Memory => IconKind::Memory,
        Resource::Disk => IconKind::Disk,
        Resource::Network => IconKind::Network,
    }
}

pub(super) fn header(ui: &mut Ui, input: &PopupInput<'_>, theme: &Theme) -> Option<PopupAction> {
    let size = Vec2::new(ui.available_width(), BUTTON);
    let (area, grip) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let grip = grip.on_hover_cursor(CursorIcon::Grab);
    let mut action = if grip.drag_started() {
        Some(PopupAction::Grab)
    } else {
        grip.dragged().then_some(PopupAction::Move)
    };
    let corner = Rect::from_min_size(area.min, Vec2::splat(BUTTON));
    if input.pinned {
        let id = ui.scope_id().with("popup_close");
        ui.scope_builder(egui::UiBuilder::new().max_rect(corner), |ui| {
            let kind = IconKind::Close;
            if icon_button(ui, id, kind, BUTTON, false, tr!(popup_close), theme).clicked() {
                action = Some(PopupAction::Close);
            }
        });
    } else {
        let icon = Rect::from_center_size(corner.center(), Vec2::splat(17.0));
        let kind = icon_of(input.meter);
        paint_icon(ui.painter(), icon, kind, theme.accent, 1.5);
    }
    let title = match input.machine {
        Some(machine) => format!(tr!(popup_title_fmt), input.meter.label(), machine),
        None => input.meter.label().to_owned(),
    };
    let font = FontId::new(14.0, semibold());
    let left = corner.right() + 6.0;
    let room = area.right() - BUTTON * BUTTON_COUNT - left - 6.0;
    let title = truncate_text(ui.painter(), &title, &font, room);
    ui.painter().text(
        egui::pos2(left, area.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        font,
        theme.text,
    );
    let buttons = area.with_min_x(area.right() - BUTTON * BUTTON_COUNT);
    ui.scope_builder(egui::UiBuilder::new().max_rect(buttons), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            action = buttons_of(ui, input, theme).or(action.take());
        });
    });
    action
}

fn buttons_of(ui: &mut Ui, input: &PopupInput<'_>, theme: &Theme) -> Option<PopupAction> {
    let mut action = None;
    let id = ui.scope_id();
    let tool = |ui: &mut Ui, key: &str, kind, active, hint| {
        icon_button(ui, id.with(key), kind, BUTTON, active, hint, theme)
    };
    let shown = input.rule.is_some();
    let rule = tool(ui, "popup_rule", IconKind::MenuBar, shown, tr!(meter_show));
    Popup::menu(&rule)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let title = RichText::new(tr!(meter_show)).size(11.0);
            ui.label(title.color(theme.text_dim));
            if let Some(rule) = rule_editor(ui, input.meter, input.rule, theme) {
                action = Some(PopupAction::Follow(rule));
            }
        });
    let open = tool(
        ui,
        "popup_open",
        IconKind::OpenWindow,
        false,
        tr!(open_heft),
    );
    if open.clicked() {
        action = Some(PopupAction::OPEN);
    }
    let more = tool(ui, "popup_more", IconKind::Settings, false, tr!(popup_more));
    Popup::menu(&more).show(|ui| {
        for (label, chosen) in [
            (tr!(popup_snapshot), PopupAction::Snapshot),
            (tr!(popup_settings), PopupAction::Settings),
            (tr!(quit_heft), PopupAction::Quit),
        ] {
            if ui.button(label).clicked() {
                action = Some(chosen);
                ui.close();
            }
        }
    });
    action
}

fn reading_of(meter: Resource, sample: Option<&TelemetrySnapshot>) -> String {
    let percent = |pct: f32| format!(tr!(meter_pct_fmt), pct);
    let text = sample.and_then(|sample| match meter {
        Resource::Cpu => Some(percent(sample.cpu.total_pct)),
        Resource::Memory => Some(percent(sample.memory.used_pct())),
        Resource::Disk => main_volume(sample)
            .map(DiskVolumeInfo::used_pct)
            .map(percent),
        Resource::Network => sample.network.map(|n| compact_rate(n.received_per_sec)),
    });
    text.unwrap_or_else(|| tr!(meter_waiting).to_owned())
}

pub(super) fn resource_tabs(
    ui: &mut Ui,
    input: &PopupInput<'_>,
    theme: &Theme,
) -> Option<PopupAction> {
    let size = Vec2::new(ui.available_width(), TAB_HEIGHT);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(area, cr(8.0), theme.surface);
    let latest = input.readings.latest.as_deref();
    let width = area.width() / Resource::ALL.len() as f32;
    let mut chosen = None;
    for (index, meter) in Resource::ALL.into_iter().enumerate() {
        let left = area.left() + width * index as f32;
        let tab = Rect::from_x_y_ranges(left..=left + width, area.y_range()).shrink(2.0);
        let active = meter == input.meter;
        let id = ui.scope_id().with(("popup_tab", meter));
        let response = ui.interact(tab, id, Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Tab, true, active, meter.label()));
        let bright = active || response.hovered();
        if bright {
            let fill = if active {
                theme.surface_hi
            } else {
                theme.stroke
            };
            ui.painter().rect_filled(tab, cr(6.0), fill);
        }
        let color = if bright { theme.text } else { theme.text_dim };
        let font = FontId::proportional(10.5);
        let value = reading_of(meter, latest);
        let text = ui.painter().layout_no_wrap(value, font, color);
        let icon = 12.0;
        let gap = 4.0;
        let start = tab.center().x - (icon + gap + text.size().x) / 2.0;
        let mark = Rect::from_center_size(
            egui::pos2(start + icon / 2.0, tab.center().y),
            Vec2::splat(icon),
        );
        let tint = if active { theme.accent } else { color };
        paint_icon(ui.painter(), mark, icon_of(meter), tint, 1.2);
        let at = egui::pos2(mark.right() + gap, tab.center().y - text.size().y / 2.0);
        ui.painter().galley(at, text, color);
        let response = response
            .on_hover_text(meter.label())
            .on_hover_cursor(CursorIcon::PointingHand);
        if response.clicked() && !active {
            chosen = Some(PopupAction::Show(meter));
        }
    }
    chosen
}

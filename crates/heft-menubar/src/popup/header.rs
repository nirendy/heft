use super::parts::percent;
use super::{PopupAction, PopupInput};
use crate::{compact_rate, main_volume};
use egui::{
    CursorIcon, FontId, Popup, PopupCloseBehavior, Rect, RichText, Role, Sense, Ui, Vec2,
    WidgetInfo,
};
use heft_core::Resource;
use heft_core::resources::{DiskVolumeInfo, TelemetrySnapshot};
use heft_ui::meters::{Panel, rule_editor};
use heft_ui::readings::low_battery;
use heft_ui::{IconKind, Theme, cr, icon_button, paint_icon, semibold, tr, truncate_text};

pub(super) const BUTTON: f32 = 24.0;
const TAB_HEIGHT: f32 = 36.0;

pub(super) fn header(ui: &mut Ui, input: &PopupInput<'_>, theme: &Theme) -> Option<PopupAction> {
    let size = Vec2::new(ui.available_width(), BUTTON);
    let (area, grip) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let grip = grip.on_hover_cursor(CursorIcon::Grab);
    let mut action = if grip.drag_started() {
        Some(PopupAction::Grab)
    } else {
        grip.dragged().then_some(PopupAction::Move)
    };
    let meter = input.panel.resource();
    let buttons_width = BUTTON * if meter.is_some() { 3.0 } else { 2.0 };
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
        let kind = input.panel.icon();
        paint_icon(ui.painter(), icon, kind, theme.accent, 1.5);
    }
    let title = match input.machine {
        Some(machine) => format!(tr!(popup_title_fmt), input.panel.label(), machine),
        None => input.panel.label().to_owned(),
    };
    let font = FontId::new(14.0, semibold());
    let left = corner.right() + 6.0;
    let room = area.right() - buttons_width - left - 6.0;
    let title = truncate_text(ui.painter(), &title, &font, room);
    ui.painter().text(
        egui::pos2(left, area.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        font,
        theme.text,
    );
    let buttons = area.with_min_x(area.right() - buttons_width);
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
    if let Some(meter) = input.panel.resource() {
        let shown = input.rule.is_some();
        let rule = tool(ui, "popup_rule", IconKind::MenuBar, shown, tr!(meter_show));
        Popup::menu(&rule)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let title = RichText::new(tr!(meter_show)).size(11.0);
                ui.label(title.color(theme.text_dim));
                if let Some(rule) = rule_editor(ui, meter, input.rule, theme) {
                    action = Some(PopupAction::Follow(meter, rule));
                }
            });
    }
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
        let choices = [
            (tr!(popup_snapshot), PopupAction::Snapshot),
            (tr!(popup_settings), PopupAction::Settings),
            (tr!(quit_heft), PopupAction::Quit),
        ];
        let saves = usize::from(input.panel != Panel::Of(Resource::Disk));
        for (label, chosen) in choices.into_iter().skip(saves) {
            if ui.button(label).clicked() {
                action = Some(chosen);
                ui.close();
            }
        }
    });
    action
}

fn reading_of(panel: Panel, sample: Option<&TelemetrySnapshot>) -> String {
    let text = sample.and_then(|sample| match panel {
        Panel::Of(Resource::Cpu) => Some(percent(sample.cpu.total_pct)),
        Panel::Of(Resource::Memory) => Some(percent(sample.memory.used_pct())),
        Panel::Of(Resource::Disk) => main_volume(sample)
            .map(DiskVolumeInfo::used_pct)
            .map(percent),
        Panel::Of(Resource::Network) => sample.network.map(|n| compact_rate(n.received_per_sec)),
        Panel::Gpu => sample.hardware.gpu_pct.map(percent),
        Panel::Battery => {
            let devices = sample.hardware.bluetooth.iter().map(|(_, level)| *level);
            let level = sample.hardware.battery_pct.or(devices.min())?;
            Some(percent(f32::from(level)))
        }
    });
    text.unwrap_or_else(|| tr!(meter_waiting).to_owned())
}

fn offered(input: &PopupInput<'_>) -> Vec<Panel> {
    let hardware = input
        .readings
        .latest
        .as_ref()
        .map(|sample| &sample.hardware);
    let mut panels = Panel::ALL.to_vec();
    panels.retain(|panel| {
        let reported = match hardware {
            Some(hardware) => panel.is_reported_by(hardware),
            None => panel.resource().is_some(),
        };
        *panel == input.panel || reported && !input.hidden.contains(panel)
    });
    panels
}

pub(super) fn panel_tabs(
    ui: &mut Ui,
    input: &PopupInput<'_>,
    theme: &Theme,
) -> Option<PopupAction> {
    let size = Vec2::new(ui.available_width(), TAB_HEIGHT);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(area, cr(8.0), theme.surface);
    let latest = input.readings.latest.as_deref();
    let font = FontId::proportional(10.5);
    let tabs: Vec<_> = offered(input)
        .into_iter()
        .map(|panel| {
            let value = reading_of(panel, latest);
            let text = ui.painter().layout_no_wrap(value, font.clone(), theme.text);
            (panel, text)
        })
        .collect();
    let taken: f32 = tabs.iter().map(|(_, text)| text.size().x).sum();
    let spare = (area.width() - taken) / tabs.len() as f32;
    let mut left = area.left();
    let mut chosen = None;
    for (panel, text) in tabs {
        let right = left + text.size().x + spare;
        let tab = Rect::from_x_y_ranges(left..=right, area.y_range()).shrink(2.0);
        left = right;
        let active = panel == input.panel;
        let id = ui.scope_id().with(("popup_tab", panel));
        let response = ui.interact(tab, id, Sense::click());
        response.widget_info(|| WidgetInfo::selected(Role::Tab, true, active, panel.label()));
        let bright = active || response.hovered();
        if bright {
            let fill = if active {
                theme.surface_hi
            } else {
                theme.stroke
            };
            ui.painter().rect_filled(tab, cr(6.0), fill);
        }
        let color = if panel == Panel::Battery
            && latest.is_some_and(|s| low_battery(&s.hardware, input.battery_alert_pct))
        {
            theme.warn
        } else if bright {
            theme.text
        } else {
            theme.text_dim
        };
        let tint = if active { theme.accent } else { color };
        let mark = Rect::from_center_size(
            egui::pos2(tab.center().x, tab.top() + 9.0),
            Vec2::splat(12.0),
        );
        paint_icon(ui.painter(), mark, panel.icon(), tint, 1.2);
        let at = egui::pos2(
            tab.center().x - text.size().x / 2.0,
            tab.bottom() - text.size().y - 2.0,
        );
        ui.painter()
            .galley_with_override_text_color(at, text, color);
        let response = response
            .on_hover_text(panel.label())
            .on_hover_cursor(CursorIcon::PointingHand);
        if response.clicked() && !active {
            chosen = Some(PopupAction::Show(panel));
        }
    }
    chosen
}

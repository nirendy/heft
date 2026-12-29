use crate::{IconKind, Theme, paint_icon, semibold};
use egui::{
    Align, FontId, Galley, Label, Layout, RichText, Sense, Sides, TextStyle, Ui, UiBuilder, Vec2,
    WidgetText,
};
use std::sync::Arc;

const PAGE_HEADER_HEIGHT: f32 = 28.0;
const PAGE_HEADER_GAP: f32 = 4.0;
const BESIDE_WIDTH: f32 = 275.0;
const NARROWEST_HOST: f32 = 40.0;

pub fn page_header(
    ui: &mut Ui,
    icon: IconKind,
    title: &str,
    theme: &Theme,
    beside: impl FnOnce(&mut Ui),
) {
    header(ui, icon, theme, |ui| {
        ui.label(title_text(title, theme));
        beside(ui);
    });
}

pub fn host_page_header(
    ui: &mut Ui,
    icon: IconKind,
    host: &str,
    page: &str,
    theme: &Theme,
    beside: impl FnOnce(&mut Ui),
) {
    header(ui, icon, theme, |ui| {
        let page = title_galley(ui, &format!(" / {page}"), theme);
        let room = ui.available_width() - BESIDE_WIDTH - page.size().x;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            host_title(ui, host, room, theme);
            ui.label(page);
        });
        beside(ui);
    });
}

pub fn host_dashboard_header(
    ui: &mut Ui,
    icon: IconKind,
    host: &str,
    theme: &Theme,
    badges: impl Fn(&mut Ui, f32),
    buttons: impl FnOnce(&mut Ui),
) {
    header(ui, icon, theme, |ui| {
        let left = |ui: &mut Ui| {
            let room_beside_badges = |ui: &mut Ui, hostname_room| {
                let mut unseen = ui.new_child(UiBuilder::new().invisible().sizing_pass());
                badges(&mut unseen, hostname_room);
                ui.available_width() - unseen.min_rect().width() - ui.spacing().item_spacing.x
            };
            let title = title_galley(ui, host, theme).size().x.ceil();
            let room = room_beside_badges(ui, 0.0);
            let hostname_room = (room - title).max(room / 2.0);
            let room = room_beside_badges(ui, hostname_room);
            host_title(ui, host, room, theme);
            badges(ui, hostname_room);
        };
        let sides = Sides::new()
            .height(PAGE_HEADER_HEIGHT)
            .shrink_left()
            .truncate();
        sides.show(ui, left, buttons);
    });
}

fn host_title(ui: &mut Ui, host: &str, room: f32, theme: &Theme) {
    ui.scope(|ui| {
        ui.set_max_width(room.max(NARROWEST_HOST));
        ui.add(Label::new(title_text(host, theme)).truncate());
    });
}

fn title_galley(ui: &Ui, text: &str, theme: &Theme) -> Arc<Galley> {
    let text = WidgetText::from(title_text(text, theme));
    text.into_galley(ui, None, f32::INFINITY, TextStyle::Body)
}

fn title_text(text: &str, theme: &Theme) -> RichText {
    let font = FontId::new(16.0, semibold());
    RichText::new(text).font(font).color(theme.text)
}

fn header(ui: &mut Ui, icon: IconKind, theme: &Theme, contents: impl FnOnce(&mut Ui)) {
    let size = Vec2::new(ui.available_width(), PAGE_HEADER_HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        let (place, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
        paint_icon(ui.painter(), place, icon, theme.accent, 1.5);
        contents(ui);
    });
    ui.add_space(PAGE_HEADER_GAP);
}

pub fn card_title_font() -> FontId {
    FontId::new(13.5, semibold())
}

pub fn card_title(ui: &mut Ui, text: &str, theme: &Theme) {
    let title = RichText::new(text).font(card_title_font());
    ui.label(title.color(theme.text));
}

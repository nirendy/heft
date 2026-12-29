use crate::{IconKind, Theme, paint_icon, semibold};
use egui::{Align, FontId, Label, Layout, RichText, Sense, TextStyle, Ui, Vec2, WidgetText};

const PAGE_HEADER_HEIGHT: f32 = 28.0;
const PAGE_HEADER_GAP: f32 = 4.0;
const BESIDE_WIDTH: f32 = 265.0;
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
        let page = title_text(&format!(" / {page}"), theme);
        let page = WidgetText::from(page).into_galley(ui, None, f32::INFINITY, TextStyle::Body);
        let room = ui.available_width() - BESIDE_WIDTH - page.size().x;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.scope(|ui| {
                ui.set_max_width(room.max(NARROWEST_HOST));
                ui.add(Label::new(title_text(host, theme)).truncate());
            });
            ui.label(page);
        });
        beside(ui);
    });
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

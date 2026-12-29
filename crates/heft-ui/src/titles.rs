use crate::{IconKind, Theme, paint_icon, semibold};
use egui::{Align, FontId, Layout, RichText, Sense, Ui, Vec2};

const PAGE_HEADER_HEIGHT: f32 = 28.0;
const PAGE_HEADER_GAP: f32 = 4.0;

pub fn page_header(
    ui: &mut Ui,
    icon: IconKind,
    title: &str,
    theme: &Theme,
    beside: impl FnOnce(&mut Ui),
) {
    let size = Vec2::new(ui.available_width(), PAGE_HEADER_HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        let (place, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
        paint_icon(ui.painter(), place, icon, theme.accent, 1.5);
        let title = RichText::new(title).font(FontId::new(16.0, semibold()));
        ui.label(title.color(theme.text));
        beside(ui);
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

use crate::buttons::{PillStyle, pill_button};
use crate::theme::{Theme, semibold};
use crate::tr;
use egui::{Align, Align2, Context, Frame, Id, Key, Layout, Modal, Response, RichText, Ui, Vec2};

const WIDTH: f32 = 420.0;
const LABEL_WIDTH: f32 = 110.0;
const BUTTON_HEIGHT: f32 = 26.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DialogAnswer {
    Pending,
    Confirmed,
    Cancelled,
}

pub struct Dialog<'a> {
    pub title: &'a str,
    pub confirm: &'a str,
    pub style: PillStyle,
}

#[derive(Default)]
pub struct DialogBody {
    pub first_field: Option<Response>,
    pub blocked: Option<&'static str>,
}

impl Dialog<'_> {
    pub fn show(
        self,
        ctx: &Context,
        theme: &Theme,
        body: impl FnOnce(&mut Ui) -> DialogBody,
    ) -> DialogAnswer {
        let id = Id::unique(("dialog", self.title));
        let layer = Modal::default_area(id).layer();
        let (opens, held) = ctx.memory(|memory| {
            let opens = !memory.areas().visible_last_frame(&layer);
            (opens, memory.focused().filter(|_| !opens))
        });
        let is_entered = ctx.text_edit_focused() && ctx.input(|i| i.key_pressed(Key::Enter));
        let place = (Align2::CENTER_CENTER, Vec2::ZERO);
        let ((is_confirmed, is_cancelled), is_dismissed) =
            show_modal(ctx, id, place, WIDTH, |ui| {
                let title = RichText::new(self.title).family(semibold()).size(15.0);
                ui.label(title.color(theme.text));
                ui.add_space(6.0);
                let body = body(ui);
                ui.add_space(10.0);
                let (confirm, cancel) = self.buttons(ui, body.blocked, theme);
                let is_unfocused = ui.memory(|memory| memory.focused().is_none())
                    && !ui.input(|i| i.key_pressed(Key::Tab));
                if opens || is_unfocused {
                    let first = body.first_field.map_or(cancel.id, |field| field.id);
                    ui.memory_mut(|memory| memory.request_focus(held.unwrap_or(first)));
                }
                (
                    body.blocked.is_none() && (confirm.clicked() || is_entered),
                    cancel.clicked(),
                )
            });
        if is_dismissed || is_cancelled {
            DialogAnswer::Cancelled
        } else if is_confirmed {
            DialogAnswer::Confirmed
        } else {
            DialogAnswer::Pending
        }
    }

    fn buttons(&self, ui: &mut Ui, blocked: Option<&str>, theme: &Theme) -> (Response, Response) {
        let row = Vec2::new(ui.available_width(), BUTTON_HEIGHT);
        let layout = Layout::right_to_left(Align::Center);
        ui.allocate_ui_with_layout(row, layout, |ui| {
            let confirm = ui
                .add_enabled_ui(blocked.is_none(), |ui| {
                    let id = ui.scope_id().with("confirm");
                    pill_button(ui, id, self.confirm, false, self.style, theme)
                })
                .inner;
            let cancel = egui::Button::new(tr!(cancel)).min_size(Vec2::new(0.0, BUTTON_HEIGHT));
            let cancel = ui.add(cancel);
            if let Some(reason) = blocked {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(RichText::new(reason).size(11.0).color(theme.text_dim));
                });
            }
            (confirm, cancel)
        })
        .inner
    }
}

pub fn show_modal<R>(
    ctx: &Context,
    id: Id,
    (align, offset): (Align2, Vec2),
    width: f32,
    contents: impl FnOnce(&mut Ui) -> R,
) -> (R, bool) {
    let area = Modal::default_area(id).anchor(align, offset);
    let modal = Modal::new(id)
        .area(area)
        .frame(Frame::window(&ctx.global_style()).inner_margin(16))
        .show(ctx, |ui| {
            ui.set_width(width);
            contents(ui)
        });
    let is_dismissed = modal.should_close();
    (modal.inner, is_dismissed)
}

pub fn dialog_fields<R>(ui: &mut Ui, fields: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Grid::new(ui.scope_id().with("fields"))
        .num_columns(2)
        .min_col_width(LABEL_WIDTH)
        .show(ui, fields)
        .inner
}

pub fn dialog_field(ui: &mut Ui, label: &str, value: &mut String, hint: &str) -> Response {
    let label = ui.label(label);
    let width = WIDTH - LABEL_WIDTH - ui.spacing().item_spacing.x;
    let field = egui::TextEdit::singleline(value)
        .hint_text(hint)
        .desired_width(width);
    let field = ui.add(field).labelled_by(label.id);
    ui.end_row();
    field
}

pub fn page_takes_keys(ctx: &Context) -> bool {
    !ctx.egui_wants_keyboard_input()
        && !egui::Popup::is_any_open(ctx)
        && ctx.memory(|memory| memory.top_modal_layer().is_none())
}

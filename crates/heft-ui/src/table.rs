use crate::theme::{Theme, with_alpha};
use crate::widgets::cr;
use egui::{
    Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Ui, Vec2,
    text::{LayoutJob, TextWrapping},
};

const HEADER_HEIGHT: f32 = 26.0;
const CELL_PADDING: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column<'a, C> {
    pub id: C,
    pub title: &'a str,
    pub width: f32,
    pub grows: bool,
    pub right_aligned: bool,
    pub editable: bool,
}

pub struct DataTable<'a, C> {
    pub columns: &'a [Column<'a, C>],
    pub sorted_by: Option<(C, bool)>,
    pub row_count: usize,
    pub row_height: f32,
    pub is_selected: &'a dyn Fn(usize) -> bool,
    pub is_editable: &'a dyn Fn(usize) -> bool,
    pub scroll_to: Option<usize>,
}

pub struct TableOutput<C> {
    pub clicked_header: Option<C>,
    pub clicked_row: Option<(usize, Option<Pos2>)>,
    pub double_clicked_row: Option<usize>,
    pub edited_cell: Option<(usize, C)>,
    pub hovered_row: Option<usize>,
    pub dragged_row: Option<usize>,
    pub hovered: bool,
}

pub struct Cell<'a> {
    pub rect: Rect,
    pub right_aligned: bool,
    pub painter: &'a Painter,
}

impl Cell<'_> {
    pub fn text(&self, text: &str, font: FontId, color: Color32) {
        self.text_from(self.rect.left(), text, font, color);
    }

    pub fn mark(&self, mark: &str, font: FontId, theme: &Theme) {
        let dot = Pos2::new(self.rect.left() + 3.0, self.rect.center().y);
        self.painter
            .circle_filled(dot, 3.0, theme.key_color(mark, 0));
        self.text_from(self.rect.left() + 12.0, mark, font, theme.text_dim);
    }

    pub fn text_from(&self, left: f32, text: &str, font: FontId, color: Color32) {
        let width = (self.rect.right() - left).max(0.0);
        if text.is_empty() || width < 4.0 {
            return;
        }
        let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = TextWrapping::truncate_at_width(width);
        let galley = self.painter.layout_job(job);
        let x = if self.right_aligned {
            self.rect.right() - galley.size().x
        } else {
            left
        };
        let y = self.rect.center().y - galley.size().y * 0.5;
        self.painter.galley(Pos2::new(x, y), galley, color);
    }
}

fn place_columns<'a, C: Copy>(
    columns: &[Column<'a, C>],
    width: f32,
) -> Vec<(Column<'a, C>, f32, f32)> {
    let needed: f32 = columns.iter().map(|column| column.width).sum();
    let growing = columns.iter().filter(|c| c.grows).count().max(1) as f32;
    let spare = (width - needed).max(0.0) / growing;
    let mut left = 0.0;
    columns
        .iter()
        .map(|&column| {
            let column_width = column.width + if column.grows { spare } else { 0.0 };
            let placed = (column, left, column_width);
            left += column_width;
            placed
        })
        .collect()
}

pub fn paint_triangle(painter: &Painter, center: Pos2, size: f32, angle: f32, color: Color32) {
    let corner = |turn: f32| center + Vec2::angled(angle + turn * std::f32::consts::TAU) * size;
    painter.add(Shape::convex_polygon(
        vec![corner(0.0), corner(1.0 / 3.0), corner(2.0 / 3.0)],
        color,
        egui::Stroke::NONE,
    ));
}

impl<C: Copy + PartialEq + std::hash::Hash + std::fmt::Debug> DataTable<'_, C> {
    pub fn show(
        self,
        ui: &mut Ui,
        theme: &Theme,
        paint_cell: impl FnMut(usize, C, Cell<'_>),
        row_menu: impl FnMut(usize, &mut Ui),
    ) -> TableOutput<C> {
        egui::ScrollArea::horizontal()
            .id_salt(ui.scope_id().with("table_columns"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let scrollbar = ui.spacing().scroll.allocated_width();
                let needed: f32 = self.columns.iter().map(|column| column.width).sum();
                ui.set_min_width((needed + scrollbar).max(ui.available_width()));
                self.show_rows(ui, theme, paint_cell, row_menu)
            })
            .inner
    }

    fn show_rows(
        self,
        ui: &mut Ui,
        theme: &Theme,
        mut paint_cell: impl FnMut(usize, C, Cell<'_>),
        mut row_menu: impl FnMut(usize, &mut Ui),
    ) -> TableOutput<C> {
        let mut output = TableOutput {
            clicked_header: None,
            clicked_row: None,
            double_clicked_row: None,
            edited_cell: None,
            hovered_row: None,
            dragged_row: None,
            hovered: false,
        };
        let scrollbar = ui.spacing().scroll.allocated_width();
        let placed = place_columns(self.columns, ui.available_width() - scrollbar);
        self.show_header(ui, theme, &placed, &mut output);
        ui.spacing_mut().item_spacing.y = 0.0;

        let area = egui::ScrollArea::vertical()
            .id_salt(ui.scope_id().with("table_rows"))
            .min_scrolled_height(0.0)
            .auto_shrink([false, false]);
        let result = area.show_rows(ui, self.row_height, self.row_count, |ui, rows| {
            let origin = ui.max_rect().left_top();
            let width = ui.available_width();
            let row_rect = |row: usize| {
                let offset = (row as f32 - rows.start as f32) * self.row_height;
                Rect::from_min_size(
                    origin + Vec2::new(0.0, offset),
                    Vec2::new(width, self.row_height),
                )
            };
            if let Some(row) = self.scroll_to {
                ui.scroll_to_rect(row_rect(row), None);
            }
            for row in rows.clone() {
                let rect = row_rect(row);
                let response = ui.interact(
                    rect,
                    ui.scope_id().with(("row", row)),
                    Sense::click_and_drag(),
                );
                let selected = (self.is_selected)(row);
                let fill = if selected {
                    with_alpha(theme.accent, 0.26)
                } else if response.hovered() {
                    with_alpha(theme.surface_hi, 0.9)
                } else if row % 2 == 1 {
                    with_alpha(theme.surface_hi, 0.28)
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(rect, cr(4.0), fill);
                if response.hovered() {
                    output.hovered_row = Some(row);
                }
                if response.drag_started_by(egui::PointerButton::Primary) {
                    output.dragged_row = Some(row);
                }
                let pointer = response
                    .hover_pos()
                    .or(response.interact_pointer_pos())
                    .or(ui.pointer_interact_pos().filter(|at| rect.contains(*at)));
                let is_editable = (self.is_editable)(row);
                let mut edited = None;
                for (column, left, column_width) in &placed {
                    let cell = Rect::from_min_size(
                        rect.min + Vec2::new(*left, 0.0),
                        Vec2::new(*column_width, rect.height()),
                    )
                    .shrink2(Vec2::new(CELL_PADDING, 0.0));
                    let whole = cell.expand2(Vec2::new(CELL_PADDING - 2.0, -2.0));
                    if is_editable
                        && column.editable
                        && pointer.is_some_and(|at| whole.contains(at))
                    {
                        edited = Some((row, column.id));
                        let edge = egui::Stroke::new(1.0_f32, with_alpha(theme.accent, 0.7));
                        let inside = egui::StrokeKind::Inside;
                        ui.painter().rect_stroke(whole, cr(4.0), edge, inside);
                        ui.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    paint_cell(
                        row,
                        column.id,
                        Cell {
                            rect: cell,
                            right_aligned: column.right_aligned,
                            painter: ui.painter(),
                        },
                    );
                }
                if response.double_clicked() {
                    output.double_clicked_row = Some(row);
                } else if response.clicked() || response.secondary_clicked() {
                    output.clicked_row = Some((row, response.interact_pointer_pos()));
                    if response.clicked() && ui.input(|i| i.modifiers.is_none()) {
                        output.edited_cell = edited;
                    }
                }
                response.context_menu(|ui| row_menu(row, ui));
            }
        });
        output.hovered = ui.rect_contains_pointer(result.inner_rect);
        output
    }

    fn show_header(
        &self,
        ui: &mut Ui,
        theme: &Theme,
        placed: &[(Column<'_, C>, f32, f32)],
        output: &mut TableOutput<C>,
    ) {
        let (header, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), HEADER_HEIGHT),
            Sense::hover(),
        );
        for (column, left, width) in placed {
            let rect = Rect::from_min_size(
                header.min + Vec2::new(*left, 0.0),
                Vec2::new(*width, HEADER_HEIGHT),
            );
            let response = ui
                .interact(
                    rect,
                    ui.scope_id().with(("header", column.id)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() {
                output.clicked_header = Some(column.id);
            }
            let sorted = self.sorted_by.filter(|(id, _)| *id == column.id);
            let color = if sorted.is_some() || response.hovered() {
                theme.text
            } else {
                theme.text_dim
            };
            let inner = rect.shrink2(Vec2::new(CELL_PADDING, 0.0));
            let (anchor, align, side) = if column.right_aligned {
                (inner.right_center(), Align2::RIGHT_CENTER, -1.0)
            } else {
                (inner.left_center(), Align2::LEFT_CENTER, 1.0)
            };
            let title = ui.painter().text(
                anchor,
                align,
                column.title,
                FontId::proportional(11.5),
                color,
            );
            if let Some((_, descending)) = sorted {
                let edge = if side > 0.0 {
                    title.right()
                } else {
                    title.left()
                };
                let quarter = std::f32::consts::FRAC_PI_2;
                paint_triangle(
                    ui.painter(),
                    Pos2::new(edge + side * 8.0, rect.center().y),
                    3.6,
                    if descending { quarter } else { -quarter },
                    theme.accent,
                );
            }
        }
        ui.painter().hline(
            header.x_range(),
            header.bottom(),
            egui::Stroke::new(1.0_f32, theme.stroke),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(id: u8, width: f32, grows: bool) -> Column<'static, u8> {
        Column {
            id,
            title: "",
            width,
            grows,
            right_aligned: false,
            editable: !grows,
        }
    }

    #[test]
    fn columns_fill_a_wide_table_and_never_disappear_from_a_narrow_one() {
        let columns = [column(1, 100.0, true), column(2, 60.0, false)];
        for (width, first) in [(400.0, 340.0), (50.0, 100.0)] {
            let placed = place_columns(&columns, width);
            assert_eq!(placed.len(), 2);
            assert_eq!((placed[0].2, placed[1].1), (first, first));
        }
    }

    fn click_a_row(events: &[&[egui::Event]]) -> (Vec<usize>, Vec<(usize, u8)>) {
        let ctx = egui::Context::default();
        let theme = crate::theme::theme_for(Default::default());
        let (mut clicked, mut edited) = (Vec::new(), Vec::new());
        for frame in events {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
                events: frame.to_vec(),
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| {
                let output = DataTable {
                    columns: &[column(1, 100.0, true), column(2, 100.0, false)],
                    sorted_by: None,
                    row_count: 5,
                    row_height: 20.0,
                    is_selected: &|_| false,
                    is_editable: &|_| true,
                    scroll_to: None,
                }
                .show(ui, &theme, |_, _, _| {}, |_, _| {});
                clicked.extend(output.clicked_row.map(|(row, _)| row));
                edited.extend(output.edited_cell);
            });
            frame.textures_delta.clear();
        }
        (clicked, edited)
    }

    #[test]
    fn a_single_click_reports_its_row_and_the_cell_to_edit() {
        use std::slice::from_ref;
        for (x, edits) in [(60.0, 0), (340.0, 1)] {
            let pos = Pos2::new(x, 80.0);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let moved = egui::Event::PointerMoved(pos);
            let gone = egui::Event::PointerGone;
            let quick: [&[_]; 4] = [&[], from_ref(&moved), &[button(true), button(false)], &[]];
            let leaving: [&[_]; 3] = [&[], from_ref(&moved), &[button(true), button(false), gone]];
            let sudden: [&[_]; 2] = [
                &[],
                &[
                    moved.clone(),
                    button(true),
                    button(false),
                    egui::Event::PointerGone,
                ],
            ];
            let slow: [&[_]; 4] = [&[], from_ref(&moved), &[button(true)], &[button(false)]];
            for events in [&quick[..], &leaving, &sudden, &slow] {
                let (clicked, edited) = click_a_row(events);
                assert_eq!((clicked.len(), edited.len()), (1, edits));
            }
        }
    }
}

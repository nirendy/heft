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
    pub drop_order: u8,
}

pub struct DataTable<'a, C> {
    pub columns: &'a [Column<'a, C>],
    pub sorted_by: Option<(C, bool)>,
    pub row_count: usize,
    pub row_height: f32,
    pub is_selected: &'a dyn Fn(usize) -> bool,
    pub scroll_to: Option<usize>,
}

pub struct TableOutput<C> {
    pub clicked_header: Option<C>,
    pub clicked_row: Option<(usize, Option<Pos2>)>,
    pub double_clicked_row: Option<usize>,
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
    let mut shown: Vec<Column<'a, C>> = columns.to_vec();
    let needed = |shown: &[Column<'a, C>]| shown.iter().map(|c| c.width).sum::<f32>();
    while needed(&shown) > width {
        let Some(last) = (0..shown.len())
            .filter(|&i| shown[i].drop_order > 0)
            .max_by_key(|&i| shown[i].drop_order)
        else {
            break;
        };
        shown.remove(last);
    }
    let growing = shown.iter().filter(|c| c.grows).count().max(1) as f32;
    let spare = (width - needed(&shown)).max(0.0) / growing;
    let mut left = 0.0;
    shown
        .into_iter()
        .map(|column| {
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
        mut paint_cell: impl FnMut(usize, C, Cell<'_>),
        mut row_menu: impl FnMut(usize, &mut Ui),
    ) -> TableOutput<C> {
        let mut output = TableOutput {
            clicked_header: None,
            clicked_row: None,
            double_clicked_row: None,
            hovered: false,
        };
        let scrollbar = ui.spacing().scroll.allocated_width();
        let placed = place_columns(self.columns, ui.available_width() - scrollbar);
        self.show_header(ui, theme, &placed, &mut output);
        ui.spacing_mut().item_spacing.y = 0.0;

        let area = egui::ScrollArea::vertical()
            .id_salt(ui.scope_id().with("table_rows"))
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
                let response = ui.interact(rect, ui.scope_id().with(("row", row)), Sense::click());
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
                for (column, left, column_width) in &placed {
                    let cell = Rect::from_min_size(
                        rect.min + Vec2::new(*left, 0.0),
                        Vec2::new(*column_width, rect.height()),
                    )
                    .shrink2(Vec2::new(CELL_PADDING, 0.0));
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

    fn column(id: u8, width: f32, grows: bool, drop_order: u8) -> Column<'static, u8> {
        Column {
            id,
            title: "",
            width,
            grows,
            right_aligned: false,
            drop_order,
        }
    }

    #[test]
    fn narrow_tables_drop_the_least_important_columns_and_fill_the_width() {
        let columns = [
            column(1, 100.0, true, 0),
            column(2, 60.0, false, 0),
            column(3, 80.0, false, 1),
            column(4, 80.0, false, 2),
        ];
        let ids = |width: f32| -> Vec<u8> {
            place_columns(&columns, width)
                .iter()
                .map(|(c, ..)| c.id)
                .collect()
        };
        assert_eq!(ids(400.0), [1, 2, 3, 4]);
        assert_eq!(ids(300.0), [1, 2, 3]);
        assert_eq!(ids(200.0), [1, 2]);
        assert_eq!(ids(50.0), [1, 2]);
        let placed = place_columns(&columns, 400.0);
        let (_, left, width) = placed.last().unwrap();
        assert_eq!(left + width, 400.0);
    }

    fn click_a_row(events: &[&[egui::Event]]) -> Vec<usize> {
        let ctx = egui::Context::default();
        let theme = crate::theme::theme_for(Default::default());
        let mut clicked = Vec::new();
        for frame in events {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))),
                events: frame.to_vec(),
                ..Default::default()
            };
            let mut frame = ctx.run_ui(input, |ui| {
                let output = DataTable {
                    columns: &[column(1, 100.0, true, 0)],
                    sorted_by: None,
                    row_count: 5,
                    row_height: 20.0,
                    is_selected: &|_| false,
                    scroll_to: None,
                }
                .show(ui, &theme, |_, _, _| {}, |_, _| {});
                clicked.extend(output.clicked_row.map(|(row, _)| row));
            });
            frame.textures_delta.clear();
        }
        clicked
    }

    #[test]
    fn a_single_click_reports_its_row() {
        use std::slice::from_ref;
        let pos = Pos2::new(60.0, 80.0);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let moved = egui::Event::PointerMoved(pos);
        let quick: [&[_]; 4] = [&[], from_ref(&moved), &[button(true), button(false)], &[]];
        let gone = egui::Event::PointerGone;
        let leaving: [&[_]; 3] = [&[], from_ref(&moved), &[button(true), button(false), gone]];
        let slow: [&[_]; 5] = [
            &[],
            from_ref(&moved),
            &[button(true)],
            &[button(false)],
            &[],
        ];
        assert_eq!(click_a_row(&leaving).len(), 1);
        assert_eq!(click_a_row(&quick).len(), 1);
        assert_eq!(click_a_row(&slow).len(), 1);
    }
}

//! Draw an entire cell. GPUI rounds each edge of a filled rectangle separately.
//! At a fractional scale both edges of a one-pixel bar can land on the same
//! pixel. Border strokes use GPUI's independent device-pixel snapping.

mod effect;
mod motion;

pub(crate) use self::effect::CursorDecoration;
use super::text::Ink;
use super::{PaneCursor, paint_span};
use crate::components::{Metrics, Screen};
use crate::theme::CursorStyle;
use gpui::{
    App, BorderStyle, Bounds, ContentMask, Edges, Hsla, PaintQuad, Pixels, Point, Window, fill,
    point, px, rgb, size,
};

pub(crate) struct Cursor {
    bounds: Bounds<Pixels>,
    grid_left: Pixels,
    style: PaneCursor,
    color: u32,
    ink: u32,
}

impl Cursor {
    pub(crate) fn locate(
        screen: &Screen,
        origin: Point<Pixels>,
        style: PaneCursor,
        metrics: &Metrics,
        partial: bool,
    ) -> Option<Self> {
        let cursor = screen.paint_cursor(partial).filter(|c| c.visible)?;
        let (column, cells) = screen.cursor_bounds()?;
        let (cell, height) = (metrics.cell_width, metrics.line_height);
        let (color, ink) = screen.cursor_colors();
        let bounds = Bounds::new(
            origin
                + point(
                    px(f32::from(column) * cell),
                    px(f32::from(cursor.row) * height),
                ),
            size(px(f32::from(cells) * cell), px(height)),
        );
        Some(Self {
            bounds,
            grid_left: origin.x,
            style,
            color,
            ink,
        })
    }

    pub(super) fn paint(
        &self,
        screen: &Screen,
        metrics: &Metrics,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.paint_quad(quad(
            self.bounds,
            self.style,
            rgb(self.color).into(),
            window.scale_factor(),
        ));

        if self.style == PaneCursor::Active(CursorStyle::Block)
            && let Some(span) = screen.cursor_span().filter(|span| span.fg != span.bg)
        {
            let at = point(
                self.grid_left + px(f32::from(span.x) * metrics.cell_width),
                self.bounds.top(),
            );
            window.with_content_mask(
                Some(ContentMask {
                    bounds: self.bounds,
                }),
                |window| {
                    paint_span(span, at, Ink::line(self.ink), metrics, None, window, cx);
                },
            );
        }
    }
}

fn quad(cell: Bounds<Pixels>, style: PaneCursor, color: Hsla, scale: f32) -> PaintQuad {
    let stroke = px(1. / scale);
    let edges = match style {
        PaneCursor::Outline => stroke.into(),
        PaneCursor::Active(CursorStyle::Bar) => Edges {
            left: stroke.min(cell.size.width),
            ..Edges::default()
        },
        PaneCursor::Active(CursorStyle::Underline) => Edges {
            bottom: (stroke * 2.).min(cell.size.height),
            ..Edges::default()
        },
        PaneCursor::Active(CursorStyle::Block) => return fill(cell, color),
    };

    let mut cursor = gpui::outline(cell, color, BorderStyle::default());
    cursor.border_widths = edges;
    cursor
}

#[cfg(test)]
mod tests {
    use super::*;
    use PaneCursor::{Active, Outline};

    #[test]
    fn cursor_strokes_keep_the_whole_cell_at_a_fractional_origin() {
        let at = point(px(10_f32.mul_add(8.5, 248.666_67)), px(60.));
        for width in [8.5, 17.] {
            let cell = Bounds::new(at, size(px(width), px(19.)));
            for scale in [1., 1.25, 1.5, 2.] {
                let stroke = px(1. / scale);
                let cursor = |style| {
                    let quad = quad(cell, style, rgb(0x11_c6_5d).into(), scale);
                    assert_eq!(quad.bounds, cell);
                    quad.border_widths
                };
                assert_eq!(
                    cursor(Active(CursorStyle::Bar)),
                    Edges {
                        left: stroke,
                        ..Edges::default()
                    }
                );
                assert_eq!(
                    cursor(Active(CursorStyle::Underline)),
                    Edges {
                        bottom: stroke * 2.,
                        ..Edges::default()
                    }
                );
                assert_eq!(cursor(Outline), Edges::from(stroke));
                assert_eq!(cursor(Active(CursorStyle::Block)), Edges::default());
            }
        }
    }

    #[test]
    fn tiny_cells_clip_the_underline() {
        let cell = Bounds::new(point(px(0.), px(0.)), size(px(1.), px(1.)));
        let cursor = quad(cell, Active(CursorStyle::Underline), rgb(0).into(), 1.);
        assert_eq!(cursor.border_widths.bottom, cell.size.height);
    }
}

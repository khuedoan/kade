//! Plain terminal rows can share a draw order. Keep decorated
//! and complex spans in their GPUI line layers so overhang and marks stay ordered.

use super::rows::Layers;
use super::{PaneStyle, Viewport, rows};
use crate::components::Metrics;
use gpui::{App, Bounds, Pixels, Point, ShapedLine, Window, point, px, rgb};
use std::sync::Once;

pub(super) fn paint(
    viewport: &Viewport,
    grid: Bounds<Pixels>,
    style: PaneStyle,
    metrics: &Metrics,
    window: &mut Window,
    cx: &mut App,
) {
    rows::paint(viewport, style, window, |y, row, slots, layers, window| {
        let top = grid.top() + px(f32::from(y) * metrics.line_height);
        for (index, span) in row.spans().iter().enumerate() {
            if span.fg == span.bg {
                continue;
            }

            let left = grid.left() + px(f32::from(span.x) * metrics.cell_width);
            let slot = slots.get_mut(index);
            super::paint_span(
                span,
                point(left, top),
                Ink {
                    color: span.fg,
                    layers,
                },
                metrics,
                slot,
                window,
                cx,
            );
        }
    });
}

pub(super) struct Ink {
    pub(super) color: u32,
    layers: Layers,
}

impl Ink {
    pub(super) const fn line(color: u32) -> Self {
        Self {
            color,
            layers: Layers::PerSpan,
        }
    }

    pub(super) fn paint(
        self,
        line: &ShapedLine,
        origin: Point<Pixels>,
        height: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) {
        match self.layers {
            Layers::PerSpan => paint_line(line, origin, height, window, cx),
            Layers::Shared => report(glyphs(line, origin, height, self.color, window)),
        }
    }
}

// GPUI's ShapedLine::paint starts its own layer. Draw the same fitted glyphs
// inside the existing text layer, with GPUI's centered baseline and clipping.
fn glyphs(
    line: &ShapedLine,
    origin: Point<Pixels>,
    height: Pixels,
    color: u32,
    window: &mut Window,
) -> gpui::Result<()> {
    let color = rgb(color).into();
    let baseline = (height - line.ascent - line.descent) / 2. + line.ascent;
    let clip = window.content_mask().bounds;

    for run in &line.runs {
        let size = window
            .text_system()
            .bounding_box(run.font_id, line.font_size)
            .size;
        for glyph in &run.glyphs {
            let at = point(origin.x + glyph.position.x, origin.y);
            if !Bounds::new(at, size).intersects(&clip) {
                continue;
            }

            let ink = at + point(px(0.), baseline) + point(px(0.), glyph.position.y);
            if glyph.is_emoji {
                window.paint_emoji(ink, run.font_id, glyph.id, line.font_size)?;
            } else {
                window.paint_glyph(ink, run.font_id, glyph.id, line.font_size, color)?;
            }
        }
    }

    Ok(())
}

/// Paint one left-aligned line. Report a renderer failure once across repaints.
pub(crate) fn paint_line(
    line: &ShapedLine,
    origin: Point<Pixels>,
    height: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    report(line.paint(origin, height, gpui::TextAlign::Left, None, window, cx));
}

fn report(result: gpui::Result<()>) {
    static REPORT: Once = Once::new();

    result.unwrap_or_else(|_| REPORT.call_once(|| tracing::warn!("Cannot paint text")));
}

mod cursor;
mod grid;
mod rows;
mod text;

pub(crate) use self::text::paint_line;
pub(crate) use cursor::{Cursor, CursorDecoration};

use self::text::Ink;
use crate::components::{Metrics, Screen};
use crate::theme;
use gpui::{
    App, Bounds, Font, GlobalElementId, Pixels, Point, SharedString, TextRun, Window, fill, point,
    px, rgb, rgba, size,
};
use kade_terminal::graphics::ImageLayer;
use kade_terminal::{Span, UnderlineStyle};
use std::slice;
use std::sync::Arc;

/// How the terminal frame covers the pane beneath it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum PaneBackground {
    /// Fill the grid with the terminal background.
    #[default]
    Opaque,
    /// Apply the inactive-pane overlay after painting the content.
    Dimmed,
    /// The pane has already painted its background beneath the terminal content.
    Transparent,
}

/// How adjacent text spans share GPUI layers.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum TextLayers {
    #[cfg(feature = "visual-tests")]
    /// Draw each span in the layer created by GPUI's line painter.
    PerSpan,
    /// Share a layer across plain rows. Preserve individual layers for complex text.
    #[default]
    GroupPlainRows,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaneCursor {
    Active(theme::CursorStyle),
    Outline,
}

/// Presentation settings specific to one view of a terminal.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct PaneStyle {
    /// Draw order for text in this frame.
    pub(crate) text_layers: TextLayers,
    /// Background and dimming policy for the pane.
    pub(crate) background: PaneBackground,
    /// Cursor shape to paint for this frame, if visible.
    pub(crate) cursor: Option<PaneCursor>,
    /// Portion of the first row above the fixed viewport, in logical pixels.
    pub(crate) scroll_offset: f32,
    /// Distance from the last cell to the start of the right padding.
    pub(crate) trailing_width: Pixels,
}

/// One immutable screen under the pane or overview card that owns its fitted rows.
#[derive(Clone, Default)]
pub(crate) struct Viewport {
    screen: Arc<Screen>,
    id: GlobalElementId,
}

impl Viewport {
    /// Capture the owner's identity before a temporary image view adds its own ID.
    pub(crate) fn capture(screen: Arc<Screen>, window: &mut Window) -> Self {
        let id = window.with_global_id(screen.viewport_id(), |id, _| id.clone());
        Self { screen, id }
    }
}

impl AsRef<Screen> for Viewport {
    fn as_ref(&self) -> &Screen {
        &self.screen
    }
}

impl PartialEq for Viewport {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.screen, &other.screen) && self.id == other.id
    }
}

/// Paint the clipped terminal grid, image layers and cursor in the given pane bounds.
pub(crate) fn paint(
    ui: theme::Ui,
    viewport: &Viewport,
    bounds: Bounds<Pixels>,
    style: PaneStyle,
    metrics: &Metrics,
    window: &mut Window,
    cx: &mut App,
) {
    let screen = &viewport.screen;
    let (cell, height) = (metrics.cell_width, metrics.line_height);
    let partial = style.scroll_offset > 0.;
    let mut grid = bounds;
    grid.origin.y -= px(style.scroll_offset);
    let dim = rgba((ui.canvas << 8) | 0x30);

    if style.trailing_width > px(0.) {
        let tail = Bounds::new(
            point(bounds.right(), bounds.top()),
            size(style.trailing_width, bounds.size.height),
        );

        for (y, color) in screen.margin_rows(partial) {
            let top = grid.top() + px(f32::from(y) * height);
            let strip = Bounds::new(
                point(tail.left(), top),
                size(style.trailing_width, px(height)),
            );
            let color = if style.background == PaneBackground::Dimmed {
                rgb(color).blend(dim)
            } else {
                rgb(color)
            };
            window.paint_quad(fill(strip.intersect(&tail), color));
        }
    }

    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        if style.background != PaneBackground::Transparent && screen.background != ui.canvas {
            window.paint_quad(fill(bounds, rgb(screen.background)));
        }

        for row in &screen.pending_fills {
            let start = grid.origin
                + point(
                    px(f32::from(row.from) * cell),
                    px(f32::from(row.row) * height),
                );
            if start.x < bounds.right() {
                window.paint_quad(fill(
                    Bounds::new(start, size(bounds.right() - start.x, px(height))),
                    rgb(row.color),
                ));
            }
        }

        screen.paint_images(ImageLayer::BelowBackground, grid, metrics, window);
        for (y, span) in screen
            .paint_spans(partial)
            .filter(|(_, span)| span.bg != screen.background)
        {
            let origin =
                grid.origin + point(px(f32::from(span.x) * cell), px(f32::from(y) * height));
            window.paint_quad(fill(
                Bounds::new(origin, size(px(f32::from(span.cells) * cell), px(height))),
                rgb(span.bg),
            ));
        }

        screen.paint_images(ImageLayer::BelowText, grid, metrics, window);

        text::paint(viewport, grid, style, metrics, window, cx);
        screen.paint_images(ImageLayer::AboveText, grid, metrics, window);

        if let Some(cursor) = style
            .cursor
            .and_then(|shape| Cursor::locate(screen, grid.origin, shape, metrics, partial))
        {
            cursor.paint(screen, metrics, window, cx);
        }

        if style.background == PaneBackground::Dimmed {
            window.paint_quad(fill(bounds, dim));
        }
    });
}

fn paint_decoration(
    decoration: kade_terminal::Decoration,
    cells: u16,
    origin: Point<Pixels>,
    color: u32,
    metrics: &Metrics,
    window: &mut Window,
) {
    let cell = metrics.cell_width;
    let height = metrics.line_height;
    let width = f32::from(cells) * cell;
    let thickness = (height / 16.).max(1. / window.scale_factor());

    let mut stroke = |x: f32, y: f32, width: f32, ink: u32, wavy: bool| {
        window.paint_underline(
            origin + point(px(x), px(y)),
            px(width),
            &gpui::UnderlineStyle {
                thickness: px(thickness),
                color: Some(rgb(ink).into()),
                wavy,
            },
        );
    };

    if decoration.overline {
        stroke(0., 0., width, color, false);
    }

    if decoration.strikethrough {
        stroke(0., height * 0.5, width, color, false);
    }

    let Some(line) = decoration.underline else {
        return;
    };
    let ink = line.color.unwrap_or(color);
    let bottom = height - thickness;
    let upper = thickness.mul_add(-2., bottom);
    match line.style {
        UnderlineStyle::Single => stroke(0., bottom, width, ink, false),
        UnderlineStyle::Double => {
            stroke(0., upper, width, ink, false);
            stroke(0., bottom, width, ink, false);
        }
        UnderlineStyle::Curly => stroke(0., upper, width, ink, true),
        style @ (UnderlineStyle::Dotted | UnderlineStyle::Dashed) => {
            let (dash, spacing) = if style == UnderlineStyle::Dotted {
                (thickness, 2. * thickness)
            } else {
                (cell * 0.65, cell)
            };

            for index in 0..=u16::MAX {
                let x = f32::from(index) * spacing;
                if x >= width {
                    break;
                }

                stroke(x, bottom, dash.min(width - x), ink, false);
            }
        }
    }
}

// Trim only one-byte, single-cell text. A space can be the base of a
// grapheme, and a multi-byte character need not occupy one column.
fn span_ink(text: &str, cells: u16) -> Option<(&str, u16, u16)> {
    let end = text.trim_end_matches(' ');
    if end.is_empty() {
        return None;
    }
    if text.len() != usize::from(cells) || !text.is_ascii() {
        return Some((text, 0, cells));
    }

    let ink = end.trim_start_matches(' ');
    let offset = u16::try_from(end.len() - ink.len()).expect("padding fits the span");
    let width = u16::try_from(ink.len()).expect("text fits the span");
    Some((ink, offset, width))
}

fn paint_span(
    span: &Span,
    origin: Point<Pixels>,
    ink: Ink,
    metrics: &Metrics,
    slot: Option<&mut grid::Slot>,
    window: &mut Window,
    cx: &mut App,
) {
    let cell = metrics.cell_width;
    let height = metrics.line_height;
    let color = ink.color;
    if let Some(decoration) = span.decoration {
        paint_decoration(decoration, span.cells, origin, color, metrics, window);
    }

    let Some((text, offset, cells)) = span_ink(&span.text, span.cells) else {
        return;
    };

    let origin = origin + point(px(f32::from(offset) * cell), px(0.));
    let run = TextRun {
        len: text.len(),
        font: metrics.styled_font(span.bold, span.italic),
        color: rgb(color).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    let text = if text.len() == span.text.len() && span.text.is_heap_allocated() {
        SharedString::from(Arc::<str>::from(span.text.clone()))
    } else {
        SharedString::new(text)
    };

    let runs = if cfg!(target_vendor = "apple") && !text.is_ascii() {
        symbol_runs(&text, &run, |ch| {
            let system = window.text_system();
            let supports = |font: &Font| {
                system
                    .advance(system.resolve_font(font), px(metrics.font_size), ch)
                    .is_ok()
            };

            !supports(&run.font)
                && !run.font.fallbacks.as_ref().is_some_and(|fallbacks| {
                    fallbacks
                        .fallback_list()
                        .iter()
                        .any(|name| supports(&gpui::font(name.clone())))
                })
        })
    } else {
        Vec::new()
    };
    let runs = if runs.is_empty() {
        slice::from_ref(&run)
    } else {
        &runs
    };

    let system = window.text_system();
    let mut line = system.shape_line(text, px(metrics.font_size), runs, None);
    if grid::needs_fit(span) {
        if let Some(layout) = grid::align(&line, cells, px(cell), slot) {
            *line = layout;
        } else {
            line = system.shape_line(line.text, px(metrics.font_size), runs, Some(px(cell)));
        }
    }

    ink.paint(&line, origin, px(height), window, cx);
}

fn symbol_runs(text: &str, base: &TextRun, missing: impl Fn(char) -> bool) -> Vec<TextRun> {
    let mut runs = Vec::new();
    let run = |len, symbols| TextRun {
        len,
        font: if symbols {
            gpui::font("FiraCode Nerd Font Mono")
        } else {
            base.font.clone()
        },
        ..base.clone()
    };

    let mut start = 0;
    let mut symbols = false;
    for (offset, ch) in text.char_indices() {
        let use_symbols = matches!(ch, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}' | '\u{100000}'..='\u{10fffd}')
            && missing(ch);
        if symbols == use_symbols {
            continue;
        }

        if offset > start {
            runs.push(run(offset - start, symbols));
        }
        start = offset;
        symbols = use_symbols;
    }

    if symbols || !runs.is_empty() {
        runs.push(run(text.len() - start, symbols));
    }

    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shaping_skips_padding_but_preserves_interior_spaces_and_clusters() {
        assert_eq!(span_ink("    ", 4), None);
        assert_eq!(span_ink("   a b   ", 9), Some(("a b", 3, 3)));
        assert_eq!(span_ink(" \u{301}", 1), Some((" \u{301}", 0, 1)));
        assert_eq!(span_ink(" 界 ", 4), Some((" 界 ", 0, 4)));
        assert_eq!(span_ink(" X", 2), Some(("X", 1, 1)));
    }

    #[test]
    fn prompt_symbols_use_the_bundled_face_only_for_missing_glyphs() {
        let run = TextRun {
            font: gpui::font("Menlo"),
            ..Default::default()
        };
        let symbols = "\u{f07c}\u{f126}\u{f0001}";

        let runs = symbol_runs(&format!("a{symbols}文b"), &run, |_| true);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].font, run.font);
        assert_eq!(runs[1].font.family.as_ref(), "FiraCode Nerd Font Mono");
        assert_eq!(runs[2].font, run.font);
        assert_eq!(
            runs.iter().map(|r| r.len).collect::<Vec<_>>(),
            [1, symbols.len(), 4]
        );

        assert_eq!(symbol_runs(symbols, &run, |_| false).len(), 0);
        assert_eq!(symbol_runs("a文b", &run, |_| true).len(), 0);
    }
}

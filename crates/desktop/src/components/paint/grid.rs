//! Place shaped text on the terminal grid without changing a glyph cluster.

use gpui::{LineLayout, Pixels, ShapedGlyphs, ShapedLine, ShapedRun};
use kade_terminal::Span;
use std::sync::Arc;

/// Fitted positions for one immutable terminal span.
#[derive(Default)]
pub(super) struct Slot {
    positions: Option<Positions>,
}

struct Positions {
    original: Arc<LineLayout>,
    fitted: Arc<LineLayout>,
    cells: u16,
    width: Pixels,
}

pub(super) const fn needs_fit(span: &Span) -> bool {
    span.force_cell_width && span.cells > 1
}

pub(super) fn align(
    line: &ShapedLine,
    cells: u16,
    width: Pixels,
    slot: Option<&mut Slot>,
) -> Option<Arc<LineLayout>> {
    if let Some(saved) = slot.as_deref().and_then(|slot| slot.positions.as_ref())
        && saved.cells == cells
        && saved.width == width
        && Arc::ptr_eq(&saved.original, line)
    {
        return Some(Arc::clone(&saved.fitted));
    }

    let fitted = fit(line, &line.text, cells, width).map(Arc::new);
    if let Some(slot) = slot {
        slot.positions = fitted.as_ref().map(|layout| Positions {
            original: Arc::clone(line),
            fitted: Arc::clone(layout),
            cells,
            width,
        });
    }

    fitted
}

/// The terminal groups one-cell characters into a span. A glyph index is a
/// UTF-8 byte offset. A ligature can skip indices and marks can repeat one.
fn fit(line: &LineLayout, text: &str, cells: u16, width: Pixels) -> Option<LineLayout> {
    let mut columns = text.char_indices().enumerate();
    let mut cluster = None;
    let mut runs = Vec::with_capacity(line.runs.len());

    for run in &line.runs {
        let mut glyphs = ShapedGlyphs::with_capacity(run.glyphs.len());
        for mut glyph in run.glyphs.iter().cloned() {
            let x = glyph.position.x;
            let (start, origin) = match cluster {
                Some((index, start, origin)) if index == glyph.index => (start, origin),
                _ => {
                    let (column, (byte, _)) =
                        columns.find(|(_, (byte, _))| *byte >= glyph.index)?;
                    if byte != glyph.index || column >= usize::from(cells) {
                        return None;
                    }

                    let origin = column * width;
                    cluster = Some((byte, x, origin));
                    (x, origin)
                }
            };

            glyph.position.x = origin + (x - start);
            glyphs.push(glyph);
        }

        runs.push(ShapedRun {
            font_id: run.font_id,
            glyphs,
        });
    }

    Some(LineLayout {
        font_size: line.font_size,
        width: usize::from(cells) * width,
        ascent: line.ascent,
        descent: line.descent,
        runs,
        len: text.len(),
    })
}

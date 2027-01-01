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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{FontId, GlyphId, ShapedGlyph, point, px};
    use std::array;

    fn line(indices: [usize; 2]) -> ShapedLine {
        let glyphs = indices
            .into_iter()
            .map(|index| ShapedGlyph {
                id: GlyphId(1),
                position: point(px(3.), px(1.)),
                index,
                is_emoji: false,
            })
            .collect();

        let mut line = ShapedLine::default();
        line.text = "ab".into();
        *line = Arc::new(LineLayout {
            runs: vec![ShapedRun {
                font_id: FontId(1),
                glyphs,
            }],
            len: 2,
            ..LineLayout::default()
        });
        line
    }

    #[test]
    fn reuse_depends_on_the_source_layout_and_cell_width() {
        let mut slot = Slot::default();
        let original = line([0, 1]);
        let first = align(&original, 2, px(7.), Some(&mut slot)).unwrap();
        let repeated = align(&original, 2, px(7.), Some(&mut slot)).unwrap();
        assert!(Arc::ptr_eq(&first, &repeated));

        let wider = align(&original, 2, px(8.5), Some(&mut slot)).unwrap();
        assert_eq!(wider.runs[0].glyphs[1].position.x, px(8.5));

        let longer = align(&original, 3, px(8.5), Some(&mut slot)).unwrap();
        assert_eq!(longer.width, px(25.5));

        let cluster = line([0, 0]);
        let shaped = align(&cluster, 2, px(8.5), Some(&mut slot)).unwrap();
        assert_eq!(shaped.runs[0].glyphs[1].position.x, px(0.));

        let reordered = line([1, 0]);
        assert!(align(&reordered, 2, px(8.5), Some(&mut slot)).is_none());
        assert_eq!(Arc::strong_count(&shaped), 1);
    }

    fn quarter(value: &str) -> Pixels {
        px(f32::from(value.parse::<i16>().expect("quarter pixels")) / 4.)
    }

    #[test]
    fn lean_glyph_positions() {
        let cases = include_str!("../../../tests/fixtures/glyphs.tsv");
        assert_eq!(cases.lines().count(), 72);

        for case in cases.lines() {
            let mut fields = case.split('\t');
            let [text, width, source, expected] = array::from_fn(|_| fields.next().unwrap());
            assert_eq!(fields.next(), None);

            let width = quarter(width);
            let cells = u16::try_from(text.chars().count()).unwrap();
            let glyphs: Vec<_> = source
                .split(',')
                .enumerate()
                .map(|(id, pair)| {
                    let (byte, x) = pair.split_once(':').unwrap();
                    ShapedGlyph {
                        id: GlyphId(u32::try_from(id).unwrap()),
                        index: byte.parse().unwrap(),
                        position: point(quarter(x), px(-2.)),
                        is_emoji: false,
                    }
                })
                .collect();

            // A fallback font can split one cluster across multiple runs.
            for chunk in [1, glyphs.len()] {
                let line = LineLayout {
                    len: text.len(),
                    runs: glyphs
                        .chunks(chunk)
                        .enumerate()
                        .map(|(id, glyphs)| ShapedRun {
                            font_id: FontId(id),
                            glyphs: glyphs.iter().cloned().collect(),
                        })
                        .collect(),
                    ..LineLayout::default()
                };

                let fitted = fit(&line, text, cells, width);
                if expected == "fallback" {
                    assert!(fitted.is_none(), "{case}");
                    continue;
                }

                let fitted = fitted.expect(case);
                assert_eq!(fitted.width, usize::from(cells) * width);
                assert_eq!(fitted.runs.len(), line.runs.len());

                let positions: Vec<_> = fitted
                    .runs
                    .iter()
                    .flat_map(|run| &run.glyphs)
                    .map(|g| g.position)
                    .collect();
                let reference: Vec<_> = expected
                    .split(',')
                    .map(|x| point(quarter(x), px(-2.)))
                    .collect();
                assert_eq!(positions, reference, "{case}");
            }
        }
    }
}

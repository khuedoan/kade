//! Navigate the live viewport and shell prompt marks.

use crate::{Emulator, Result, ScrollbackAmount};
use ghostty_vt::screen::{Row, RowSemanticPrompt};
use ghostty_vt::terminal::{Point, PointCoordinate, ScrollViewport};
use std::mem;
use std::ops::Range;

/// A limit of the terminal history.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ScrollbackEdge {
    /// The first row still in memory.
    Top,
    /// The page with the most recent output.
    Bottom,
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "Round to whole lines and saturate large page counts before clamping to history"
)]
fn page_lines(rows: u16, fraction: f32) -> isize {
    let lines = (f32::from(rows) * fraction.abs()).round().max(1.);
    lines.copysign(fraction) as isize
}

impl Emulator {
    pub(super) fn reveal_copy_row(&mut self, row: u64, offset: u64) -> u16 {
        let top = offset
            .min(row)
            .max(row.saturating_sub(u64::from(self.dimensions.rows.saturating_sub(1))));
        if top != offset {
            self.scroll_to_row(top);
        }

        u16::try_from(row - top).expect("copy cursor fits the visible rows")
    }

    fn move_viewport(&mut self, target: ScrollViewport) {
        self.scroll_offset = 0.;
        self.term.get().scroll_viewport(target);
        self.dirty = true;
    }

    #[expect(
        clippy::float_cmp,
        reason = "Every change to the stored pixel offset requires a redraw"
    )]
    fn shift_viewport(&mut self, rows: isize, offset: f32) -> bool {
        let Ok((row, bottom)) = self.scroll_position() else {
            return false;
        };
        let up = isize::try_from(row).unwrap_or(isize::MAX);
        let down = isize::try_from(bottom.saturating_sub(row)).unwrap_or(isize::MAX);
        let offset = if rows < -up || rows >= down {
            0.
        } else {
            offset
        };
        let rows = rows.clamp(-up, down);
        let changed = self.scroll_offset != offset;
        self.scroll_offset = offset;
        if rows != 0 {
            self.term.get().scroll_viewport(ScrollViewport::Delta(rows));
            self.viewport_shift = self.viewport_shift.saturating_add(rows);
        }
        rows != 0 || changed
    }

    /// Distance in logical pixels from the top of the first row to the viewport.
    #[must_use]
    pub const fn scroll_offset(&self) -> f32 {
        self.scroll_offset
    }

    /// Align the viewport for keyboard navigation.
    pub fn align_scroll(&mut self) -> bool {
        mem::take(&mut self.scroll_offset) != 0.
    }

    /// Move by a signed pixel distance. Negative values reveal older output.
    /// Only crossing a row boundary invalidates the cached terminal frame.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Saturate whole row counts before clamping to available history"
    )]
    pub fn scroll_pixels(&mut self, pixels: f32, line_height: f32) -> bool {
        if !pixels.is_finite() || pixels == 0. || !line_height.is_finite() || line_height <= 0. {
            return false;
        }
        let total = self.scroll_offset + pixels;
        let nearest = (total / line_height).round();
        let boundary = nearest * line_height;
        let remainder = total - boundary;

        let (delta, offset) =
            if self.scroll_offset > 0. && remainder.abs() <= 4. * f32::EPSILON * line_height {
                (nearest as isize, 0.)
            } else if remainder < 0. {
                (
                    (nearest as isize).saturating_sub(1),
                    line_height + remainder,
                )
            } else {
                (nearest as isize, remainder)
            };

        self.shift_viewport(delta, offset.min(line_height.next_down()))
    }

    /// Restore an absolute row from the scroll bar, limited to the available history.
    pub fn scroll_to_row(&mut self, row: u64) {
        self.move_viewport(ScrollViewport::Row(
            usize::try_from(row).unwrap_or(usize::MAX),
        ));
    }

    /// Move the viewport by a signed number of lines. Negative values move up.
    pub fn scroll(&mut self, delta: i32) {
        self.move_viewport(ScrollViewport::Delta(delta as isize));
    }

    /// Move by lines or a fraction of a page. Return whether the visible rows or their pixel
    /// offset changed.
    pub fn scroll_by(&mut self, amount: ScrollbackAmount) -> bool {
        let delta = match amount {
            ScrollbackAmount::Lines(lines) => lines as isize,
            ScrollbackAmount::PageFraction(fraction) if fraction.is_finite() && fraction != 0. => {
                page_lines(self.dimensions.rows, fraction)
            }
            ScrollbackAmount::PageFraction(_) => 0,
        };

        delta != 0 && self.shift_viewport(delta, 0.)
    }

    /// Align the first or last page to whole rows. Return whether the view changed.
    pub fn scroll_to_edge(&mut self, edge: ScrollbackEdge) -> bool {
        let Ok((row, last)) = self.scroll_position() else {
            return false;
        };

        let (target, viewport) = match edge {
            ScrollbackEdge::Top => (0, ScrollViewport::Top),
            ScrollbackEdge::Bottom => (last, ScrollViewport::Bottom),
        };
        if row == target {
            return self.align_scroll();
        }

        self.move_viewport(viewport);
        true
    }

    /// Move to the next shell prompt in the requested direction. Return whether the view
    /// changed.
    ///
    /// # Errors
    /// Fails if the terminal cannot read the current or resulting scroll position.
    pub fn jump_to_prompt(&mut self, older: bool) -> Result<bool> {
        let terminal = self.term.get();
        let scrollbar = terminal.scrollbar()?;
        let offset = u32::try_from(scrollbar.offset)?;
        let last = u32::try_from(scrollbar.total)?;

        let semantic_prompt = |row| {
            terminal
                .grid_ref(Point::Screen(PointCoordinate { x: 0, y: row }))
                .and_then(|cell| cell.row())
                .and_then(Row::semantic_prompt)
                .unwrap_or(RowSemanticPrompt::None)
        };
        let is_prompt = |row: &u32| semantic_prompt(*row) == RowSemanticPrompt::Prompt;

        let prompt = if older {
            (0..offset).rev().find(is_prompt)
        } else {
            (offset.saturating_add(1)..last).find(is_prompt)
        };

        let target = match prompt {
            Some(row) => ScrollViewport::Row(row as usize),
            None if !older && semantic_prompt(offset) != RowSemanticPrompt::None => {
                ScrollViewport::Bottom
            }
            None => return Ok(false),
        };

        terminal.scroll_viewport(target);
        let changed = terminal.scrollbar()?.offset != scrollbar.offset;
        self.dirty |= changed;

        Ok(self.align_scroll() || changed)
    }

    // Ghostty's viewport ends at the last full row. Pixel scrolling can expose one
    // more row, which is addressable only in screen coordinates.
    pub(super) fn visible_rows(&mut self) -> Result<Range<u32>> {
        let (top, bottom) = self.scroll_position()?;
        let extra = self.scroll_offset > 0. && top < bottom;
        let end = top + u64::from(self.dimensions.rows) + u64::from(extra);
        Ok(u32::try_from(top)?..u32::try_from(end)?)
    }

    /// Return the index of the top row and its maximum value. Both indices start at zero.
    ///
    /// # Errors
    /// Fails if the terminal cannot read its scroll bar.
    pub fn scroll_position(&mut self) -> Result<(u64, u64)> {
        let scrollbar = self.term.get().scrollbar()?;
        Ok((
            scrollbar.offset,
            scrollbar.total.saturating_sub(scrollbar.len),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GridSize, screen};
    use anyhow::Result;
    use std::ptr;
    use std::sync::Arc;

    fn sample() -> Result<Emulator> {
        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize {
            columns: 40,
            rows: 3,
        })?;
        terminal.feed(b"one\r\ntwo\r\nthree\r\nfour\r\nfive");

        Ok(terminal)
    }

    #[test]
    fn small_deltas_reveal_one_more_row_without_resizing_or_rebuilding() -> Result<()> {
        let mut terminal = sample()?;
        assert_eq!(terminal.scroll_position()?, (2, 2));

        assert!(terminal.scroll_pixels(-1., 14.));
        assert_eq!(terminal.scroll_position()?, (1, 2));
        let frame = terminal.screen()?;
        assert_eq!(terminal.scroll_offset(), 13.);
        assert_eq!(
            terminal.dimensions(),
            GridSize {
                columns: 40,
                rows: 3
            }
        );
        assert_eq!(frame.grid_text(), "two\nthree\nfour");

        let spans = |partial| {
            frame
                .paint_spans(partial)
                .map(|(_, span)| span.text.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(spans(false), ["two", "three", "four"]);
        assert_eq!(spans(true), ["two", "three", "four", "five"]);
        assert_eq!(
            frame.paint_cursor(true).map(|c| (c.column, c.row)),
            Some((4, 3))
        );
        assert_eq!(frame.paint_cursor(false), None);

        for pixel in (0..13_u8).rev() {
            assert!(terminal.scroll_pixels(-1., 14.));
            assert_eq!(terminal.scroll_offset(), f32::from(pixel));
            assert!(Arc::ptr_eq(&frame, &terminal.screen()?));
        }

        assert_eq!(terminal.scroll_position()?, (1, 2));

        assert!(terminal.scroll_pixels(14., 14.));
        assert_eq!(terminal.scroll_position()?, (2, 2));
        assert_eq!(terminal.scroll_offset(), 0.);
        assert_eq!(terminal.screen()?.paint_spans(true).count(), 3);

        Ok(())
    }

    #[test]
    fn a_viewport_shift_reuses_text_and_updates_row_numbers() -> Result<()> {
        let mut terminal = sample()?;
        let before = terminal.screen()?;
        let first = before.spans().next().unwrap();

        assert!(terminal.scroll_pixels(-4., 14.));
        let next = terminal.screen()?;
        let (y, moved) = next.paint_spans(true).nth(1).unwrap();
        assert_eq!(y, 1);
        assert!(ptr::eq(first, moved));

        let overscan = next.paint_spans(true).last().unwrap().1;
        terminal.scroll_pixels(-14., 14.);
        terminal.scroll_pixels(18., 14.);
        let back = terminal.screen()?;
        assert_eq!(back, before);
        assert!(ptr::eq(overscan, back.spans().last().unwrap()));

        Ok(())
    }

    #[test]
    fn reused_rows_match_a_full_render_after_scrolling_and_edits() -> Result<()> {
        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize {
            columns: 31,
            rows: 8,
        })?;

        for line in 0..50 {
            terminal.feed(format!("\x1b[3{}mline {line} 界\x1b[0m\r\n", line % 8).as_bytes());
        }

        terminal.start_selection(2, 2, false)?;
        terminal.extend_selection(7, 6)?;
        terminal.screen()?;

        for (n, distance) in [
            -1., -28., -6., -126., 17., 121., -18., 8., 32., 800., -6., -701., 42., 334.,
        ]
        .into_iter()
        .enumerate()
        {
            terminal.scroll_pixels(distance, 14.);
            if n == 7 {
                terminal.feed(b"new output\r\n");
            }

            if n == 8 {
                terminal.clear_selection()?;
            }

            let frame = terminal.screen()?;
            terminal.state = screen::render_state()?;
            terminal.redraw = true;
            assert_eq!(frame, terminal.screen()?, "step {n}");
        }

        Ok(())
    }

    #[test]
    fn column_resize_preserves_the_partial_row() -> Result<()> {
        let mut terminal = sample()?;
        assert!(terminal.scroll_pixels(-1., 14.));
        let before = terminal.screen()?;

        terminal.resize(GridSize {
            columns: 39,
            rows: 3,
        })?;

        assert_eq!(terminal.screen()?.grid_text(), before.grid_text());
        assert_eq!(terminal.scroll_offset(), 13.);

        Ok(())
    }

    #[test]
    fn selection_and_links_include_only_the_exposed_bottom_row() -> Result<()> {
        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize {
            columns: 48,
            rows: 3,
        })?;
        terminal.feed(b"one\r\ntwo\r\nthree\r\nhttps://example.org/next");
        terminal.scroll(-1);
        assert_eq!(terminal.link_at(3, 3), None);

        assert!(terminal.scroll_pixels(4., 14.));
        assert_eq!(
            terminal.link_at(3, 3),
            Some(crate::TerminalLink::Web(
                "https://example.org/next".to_owned()
            ))
        );

        terminal.start_selection(0, 2, false)?;
        assert!(terminal.extend_selection(4, 3)?);
        assert_eq!(terminal.copy_selection()?.as_deref(), Some("three\nhttps"));
        let frame = terminal.screen()?;
        assert!(frame.paint_spans(true).any(|(y, s)| y == 3
            && s.text == "https"
            && s.bg == terminal.colors.selection_background));

        terminal.clear_selection()?;
        assert!(terminal.scroll_pixels(10., 14.));
        assert_eq!(terminal.link_at(3, 3), None);

        Ok(())
    }

    #[test]
    fn partial_frames_match_a_fresh_render_during_output_and_screen_changes() -> Result<()> {
        let mut terminal = sample()?;

        for (distance, bytes) in [
            (-4., b"" as &[u8]),
            (-1., b"\rFIVE"),
            (-11., b"\r\nsix"),
            (5., b"\x1b[?1049hother"),
            (0., b"\x1b[?1049l"),
            (-1., b"\x1b[3J"),
        ] {
            terminal.scroll_pixels(distance, 14.);
            terminal.feed(bytes);
            let frame = terminal.screen()?;

            terminal.state = screen::render_state()?;
            terminal.redraw = true;
            assert_eq!(frame, terminal.screen()?);

            let (row, bottom) = terminal.scroll_position()?;
            if row == bottom {
                assert_eq!(terminal.scroll_offset(), 0.);
            }
        }

        Ok(())
    }

    #[test]
    fn lean_pixel_scroll() -> Result<()> {
        let traces = include_str!("../tests/fixtures/pixels.tsv");
        assert_eq!(traces.lines().count(), 24);

        for line in traces.lines() {
            let values = line
                .split('\t')
                .map(str::parse::<i16>)
                .collect::<Result<Vec<_>, _>>()?;
            let (&[last, height], steps) = values.split_first_chunk().unwrap();
            let (steps, []) = steps.as_chunks::<3>() else {
                anyhow::bail!("Incomplete pixel scroll step in {line}");
            };
            assert_eq!(steps.len(), 20);

            let mut terminal = Emulator::try_new()?;
            terminal.resize(GridSize {
                columns: 16,
                rows: 3,
            })?;
            terminal.feed(&b"line\r\n".repeat(usize::try_from(last)? + 2));

            let mut previous = (last, 0);
            for &[delta, row, shift] in steps {
                let moved = terminal.scroll_pixels(f32::from(delta) / 4., f32::from(height) / 4.);
                assert_eq!(moved, previous != (row, shift), "{line}, delta {delta}");
                assert_eq!(
                    terminal.scroll_position()?,
                    (u64::try_from(row)?, u64::try_from(last)?)
                );
                assert_eq!(
                    terminal.scroll_offset(),
                    f32::from(shift) / 4.,
                    "{line}, delta {delta}"
                );

                previous = (row, shift);
            }
        }

        Ok(())
    }

    #[test]
    fn whole_row_scrolls_at_fractional_heights_leave_no_extra_pixels() -> Result<()> {
        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize {
            columns: 16,
            rows: 3,
        })?;
        terminal.feed(&b"line\r\n".repeat(12));
        terminal.scroll_to_row(2);

        for height in [10.9, 11.1, 12.2, 13.4, 17.8, 19.6] {
            assert!(terminal.scroll_pixels(3. * height, height));
            assert_eq!(terminal.scroll_position()?, (5, 10));
            assert_eq!(terminal.scroll_offset(), 0., "height {height}");

            assert!(terminal.scroll_pixels(-3. * height, height));
            assert_eq!(terminal.scroll_position()?, (2, 10));
            assert_eq!(terminal.scroll_offset(), 0., "height {height}");
        }

        assert!(terminal.scroll_pixels(-f32::EPSILON, 14.));
        assert!((0.0..14.0).contains(&terminal.scroll_offset()));

        Ok(())
    }

    #[test]
    fn reversing_fractional_pixels_resumes_live_output() -> Result<()> {
        let mut terminal = sample()?;

        for delta in [-0.1, -0.1, 0.2] {
            assert!(terminal.scroll_pixels(delta, 14.));
        }

        assert_eq!(terminal.scroll_position()?, (2, 2));
        assert_eq!(terminal.scroll_offset(), 0.);

        terminal.feed(b"\r\nsix");
        assert_eq!(terminal.scroll_position()?, (3, 3));
        assert!(terminal.screen()?.grid_text().contains("six"));

        Ok(())
    }

    #[test]
    fn reversing_at_either_edge_has_no_accumulated_motion() -> Result<()> {
        let mut terminal = sample()?;
        assert!(!terminal.scroll_pixels(1000., 14.));
        assert!(terminal.scroll_pixels(-0.5, 14.));
        assert_eq!(terminal.scroll_offset(), 13.5);
        assert!(terminal.scroll_pixels(0.5, 14.));
        assert_eq!(terminal.scroll_position()?, (2, 2));

        assert!(terminal.scroll_pixels(f32::MIN, 14.));
        assert!(!terminal.scroll_pixels(-200., 14.));
        assert_eq!(terminal.scroll_position()?, (0, 2));
        assert!(terminal.scroll_pixels(0.5, 14.));
        assert_eq!(terminal.scroll_offset(), 0.5);
        assert!(terminal.scroll_to_edge(ScrollbackEdge::Top));
        assert_eq!(terminal.scroll_offset(), 0.);

        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.] {
            assert!(!terminal.scroll_pixels(bad, 14.));
            assert!(!terminal.scroll_pixels(1., bad));
        }

        assert!(terminal.scroll_pixels(f32::MAX, 14.));
        assert_eq!(terminal.scroll_position()?, (2, 2));

        Ok(())
    }
}

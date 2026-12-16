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

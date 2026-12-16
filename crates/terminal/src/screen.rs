//! Build a frame from dirty terminal rows, sharing all unchanged rows.

mod background;

use crate::graphics::ImagePlacement;
use crate::{CellSize, Emulator, Result, TextPalette, theme};
pub use background::RowExtension;
use ghostty_vt::render::{
    CellIteration, CellIterator, Colors, Cursor, Dirty, Overscan, RenderState, RowIteration,
};
use ghostty_vt::screen::{CellContentTag, CellWide, Screen as ActiveScreen};
use ghostty_vt::style::{self, RgbColor, Style, StyleColor};
use ghostty_vt::terminal::Terminal;
use smol_str::{SmolStr, SmolStrBuilder};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{iter, mem};

pub(super) fn render_state() -> Result<RenderState> {
    let mut state = RenderState::new()?;

    state.set_overscan(Overscan { above: 0, below: 1 })?;
    Ok(state)
}

/// Stroke pattern to draw below the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnderlineStyle {
    /// One solid stroke.
    Single,
    /// Two parallel strokes.
    Double,
    /// A wave.
    Curly,
    /// A row of dots.
    Dotted,
    /// A row of dashes.
    Dashed,
}

/// The color applies only to the underline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Underline {
    /// Stroke pattern.
    pub style: UnderlineStyle,
    /// Explicit RGB value, or the foreground color when absent.
    pub color: Option<u32>,
}

/// Line decorations shared by every cell in a span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decoration {
    /// Draw a line below the text.
    pub underline: Option<Underline>,
    /// Draw a line through the text.
    pub strikethrough: bool,
    /// Draw a line above the text.
    pub overline: bool,
}

impl Decoration {
    fn from_style(style: Style, palette: &[RgbColor; 256]) -> Option<Self> {
        if style.invisible {
            return None;
        }
        let underline = match style.underline {
            style::Underline::None if !style.strikethrough && !style.overline => return None,
            style::Underline::None => None,
            stroke => Some(Underline {
                style: match stroke {
                    style::Underline::Double => UnderlineStyle::Double,
                    style::Underline::Curly => UnderlineStyle::Curly,
                    style::Underline::Dotted => UnderlineStyle::Dotted,
                    style::Underline::Dashed => UnderlineStyle::Dashed,
                    _ => UnderlineStyle::Single,
                },
                color: resolve(style.underline_color, palette),
            }),
        };

        Some(Self {
            underline,
            strikethrough: style.strikethrough,
            overline: style.overline,
        })
    }
}

/// A run of adjacent cells with the same paint attributes. Wide and multi-codepoint graphemes
/// occupy separate spans.
#[derive(Debug, PartialEq, Eq)]
pub struct Span<Text = SmolStr> {
    /// Column of the first cell, starting at zero.
    pub x: u16,
    /// Terminal width of the run in cells.
    pub cells: u16,
    /// Text to shape as a unit.
    pub text: Text,
    /// Foreground RGB after selection and contrast adjustments.
    pub fg: u32,
    /// Original text color used if the cursor fill matches the background.
    cursor_fallback: u32,
    /// Background RGB after selection and inverse video.
    pub bg: u32,
    /// Use the bold font weight.
    pub bold: bool,
    /// Use the italic font face.
    pub italic: bool,
    /// Additional lines to paint across the run.
    pub decoration: Option<Decoration>,
    /// Place each character in one cell even if the font gives it a different advance.
    pub force_cell_width: bool,
}

impl Span {
    fn apply_contrast(&mut self) {
        let adjusted = theme::readable(self.fg, self.bg);
        self.cursor_fallback = if self.cursor_fallback == self.fg {
            adjusted
        } else {
            theme::readable(self.cursor_fallback, self.bg)
        };
        self.fg = adjusted;
    }
}

impl Span<SmolStrBuilder> {
    fn finish(self) -> Span {
        Span {
            x: self.x,
            cells: self.cells,
            text: self.text.finish(),
            fg: self.fg,
            cursor_fallback: self.cursor_fallback,
            bg: self.bg,
            bold: self.bold,
            italic: self.italic,
            decoration: self.decoration,
            force_cell_width: self.force_cell_width,
        }
    }
}

/// Immutable cell runs from one viewport row. The same row can move during scrolling.
#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    spans: Box<[Span]>,
    edge_background: u32,
    solid_background: bool,
    selected: bool,
}

impl Row {
    /// Runs in reading order, including backgrounds and decorations.
    #[must_use]
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }
}

/// An immutable terminal frame. Unchanged rows can share storage with earlier frames.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Screen {
    rows: Arc<Vec<Arc<Row>>>,
    below: Option<Arc<Row>>,
    editor_columns: Option<u16>,
    /// Backgrounds awaiting a redraw after a change of width on the alternate screen.
    pub pending_fills: Vec<RowExtension>,
    /// Kitty image placements sorted by layer and stacking order.
    pub images: Vec<ImagePlacement>,
    /// Cell size in pixels reported to the terminal.
    pub cell_pixels: CellSize,
    foreground: u32,
    /// Cursor in the main grid. Use [`Self::paint_cursor`] when pixel scrolling is active.
    pub cursor: Option<ViewportCursor>,
    below_cursor: Option<ViewportCursor>,
    /// Default RGB fill for cells with no background override.
    pub background: u32,
    /// Requested cursor RGB before the contrast adjustment.
    pub cursor_color: u32,
}

/// Cursor state at a zero-based viewport position, including a hidden cursor used for text
/// input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewportCursor {
    /// Column of the insertion point.
    pub column: u16,
    /// Row of the insertion point.
    pub row: u16,
    /// Whether the program requests a cursor on screen.
    pub visible: bool,
    /// Shape requested by the program or the configured default.
    pub style: theme::CursorStyle,
    /// Whether the program requests blinking.
    pub blinking: bool,
    /// Whether the terminal reports a password prompt.
    pub password_input: bool,
}

impl ViewportCursor {
    fn locate(
        cursor: Cursor,
        style: theme::CursorStyle,
        terminal: &Terminal,
        below: bool,
    ) -> Result<(Option<Self>, Option<Self>)> {
        let at = |column, row| Self {
            column,
            row,
            visible: cursor.visible,
            style,
            blinking: cursor.blinking,
            password_input: cursor.password_input,
        };

        if let Some(point) = cursor.viewport {
            return Ok((Some(at(point.x, point.y)), None));
        }

        // Ghostty excludes the overscan row from its cursor coordinates.
        if below {
            let bar = terminal.scrollbar()?;
            let active = bar.total.saturating_sub(bar.len);
            if active + u64::from(terminal.cursor_y()?) == bar.offset + bar.len {
                return Ok((None, Some(at(terminal.cursor_x()?, terminal.rows()?))));
            }
        }

        Ok((None, None))
    }
}

impl Screen {
    /// Locate the cursor, including the row below the grid only during a partial scroll.
    #[must_use]
    pub fn paint_cursor(&self, partial: bool) -> Option<ViewportCursor> {
        self.cursor
            .or_else(|| self.below_cursor.filter(|_| partial))
    }

    /// Return the text run under the cursor, if the cell has painted content.
    #[must_use]
    pub fn cursor_span(&self) -> Option<&Span> {
        let cursor = self.paint_cursor(true)?;
        self.rows
            .get(usize::from(cursor.row))
            .or(self.below.as_ref())?
            .spans
            .iter()
            .find(|span| (span.x..span.x + span.cells).contains(&cursor.column))
    }

    /// Return the starting column and width in cells. Either half of a wide glyph selects both
    /// cells.
    #[must_use]
    pub fn cursor_bounds(&self) -> Option<(u16, u16)> {
        let cursor = self.paint_cursor(true)?;
        Some(match self.cursor_span() {
            Some(span) if !span.force_cell_width && span.cells == 2 => (span.x, 2),
            _ => (cursor.column, 1),
        })
    }

    /// Return the cursor fill and text colors with contrast against the cell background.
    #[must_use]
    pub fn cursor_colors(&self) -> (u32, u32) {
        let span = self.cursor_span();
        let background = span.map_or(self.background, |span| span.bg);
        let foreground = span.map_or(self.foreground, |span| span.cursor_fallback);

        let fill = if self.cursor_color == background {
            foreground
        } else {
            self.cursor_color
        };
        (theme::readable_accent(fill, background), background)
    }

    /// Visit the text runs in the main grid in reading order.
    pub fn spans(&self) -> impl Iterator<Item = &Span> {
        self.rows.iter().flat_map(|row| row.spans.iter())
    }

    /// Rows in paint order. Unchanged rows retain their identity across frames.
    /// Include the row below the grid during a partial scroll.
    pub fn paint_rows(&self, partial: bool) -> impl Iterator<Item = (u16, &Arc<Row>)> + Clone {
        let visible = self
            .rows
            .iter()
            .chain(self.below.iter().filter(move |_| partial));
        (0_u16..).zip(visible)
    }

    /// Include the row below the grid only when part of it is on screen.
    pub fn paint_spans(&self, partial: bool) -> impl Iterator<Item = (u16, &Span)> {
        self.paint_rows(partial)
            .flat_map(|(y, row)| row.spans.iter().map(move |span| (y, span)))
    }

    fn shifted_row(&self, y: u16, shift: isize) -> Option<&Arc<Row>> {
        let index = usize::from(y).checked_add_signed(shift)?;
        if index == self.rows.len() {
            self.below.as_ref()
        } else {
            self.rows.get(index)
        }
    }

    fn set_row(&mut self, y: u16, height: usize, row: Arc<Row>) {
        let index = usize::from(y);
        if index == height {
            self.below = Some(row);
        } else {
            let rows = Arc::make_mut(&mut self.rows);
            if index == rows.len() {
                rows.push(row);
            } else {
                rows[index] = row;
            }
        }
    }

    /// Read the main grid in row order. Keep gaps and interior blank lines, omit trailing
    /// whitespace and exclude the extra row used for pixel scrolling.
    #[must_use]
    pub fn grid_text(&self) -> String {
        let mut text = String::new();
        for row in self.rows.iter() {
            let mut column = 0;
            for span in &row.spans {
                text.extend(iter::repeat_n(' ', usize::from(span.x - column)));
                text.push_str(&span.text);
                column = span.x + span.cells;
            }

            text.truncate(text.trim_end_matches(' ').len());
            text.push('\n');
        }

        text.truncate(text.trim_end().len());
        text
    }
}

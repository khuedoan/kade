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

/// The result of polling the terminal for a visible update.
pub enum FrameUpdate {
    /// A new screen is available.
    Ready(Arc<Screen>),
    /// Keep the last screen until this deadline or an end marker.
    Deferred(Instant),
    /// No terminal cells or viewport state changed.
    Unchanged,
}

impl Emulator {
    /// Deadline of the first pending synchronized update.
    #[must_use]
    pub const fn render_deadline(&self) -> Option<Instant> {
        self.hold_until
    }

    pub(crate) fn observe_hold(&mut self, now: Instant) -> Result<()> {
        if self.hold_until.is_none() && self.synchronized_output()? {
            self.hold_until = Some(now + Duration::from_secs(1));
        }
        Ok(())
    }

    /// Poll mode 2026 once per frame. Consecutive writes share one deadline.
    ///
    /// # Errors
    /// Returns an error if the emulator cannot read the mode or render the screen.
    pub fn frame(&mut self, now: Instant) -> Result<FrameUpdate> {
        if self.synchronized_output()? {
            let deadline = *self
                .hold_until
                .get_or_insert_with(|| now + Duration::from_secs(1));
            if now < deadline {
                return Ok(FrameUpdate::Deferred(deadline));
            }
            self.expire_render_hold()?;
        }
        self.hold_until = None;
        if self.needs_render() {
            Ok(FrameUpdate::Ready(self.screen()?))
        } else {
            Ok(FrameUpdate::Unchanged)
        }
    }

    const fn needs_render(&self) -> bool {
        self.dirty || self.redraw || self.viewport_shift != 0
    }
}

impl Emulator {
    /// Return a shared frame. Refresh changed rows and reuse rows that only moved during a
    /// scroll.
    ///
    /// # Errors
    /// Fails if the renderer cannot read terminal state, image placements or cell contents.
    pub fn screen(&mut self) -> Result<Arc<Screen>> {
        if !self.needs_render() {
            return Ok(Arc::clone(&self.screen));
        }

        self.screen = Arc::new(self.render_screen()?);
        self.viewport_shift = 0;
        self.dirty = false;
        self.redraw = false;

        Ok(Arc::clone(&self.screen))
    }

    fn render_screen(&mut self) -> Result<Screen> {
        let terminal = self.term.get();
        let state = self.state.update(terminal)?;
        let colors = state.colors()?;
        let foreground = rgb(colors.foreground);
        let background = rgb(colors.background);
        let height = usize::from(state.rows()?);

        let scrolling = self.viewport_shift != 0 && !self.dirty && !self.redraw;
        let below = state.overscan()?.below != 0;
        if !below {
            self.scroll_offset = 0.;
        }

        if scrolling
            || self.redraw
            || self.screen.rows.len() != height
            || self.screen.below.is_some() != below
            || self.screen.foreground != foreground
            || self.screen.background != background
        {
            state.set_dirty(Dirty::Full)?;
        }
        let full = state.dirty()? == Dirty::Full;

        let mut cursor = state.cursor()?;
        let shape = self.cursor_defaults.resolve(terminal, &mut cursor)?;
        let (cursor, below_cursor) = ViewportCursor::locate(cursor, shape, terminal, below)?;

        let mut images = Vec::new();
        let mut placements = self.images.update(&state)?;
        while let Some(image) = placements.next() {
            images.push(ImagePlacement::new(image?));
        }
        images.sort_by_key(|image| (image.layer, image.z));

        let mut screen = Screen {
            images,
            editor_columns: (terminal.active_screen()? == ActiveScreen::Alternate)
                .then_some(self.dimensions.columns),
            pending_fills: Vec::new(),
            cell_pixels: self.cell,
            rows: if full {
                Arc::new(Vec::with_capacity(height))
            } else {
                Arc::clone(&self.screen.rows)
            },
            below: if full {
                None
            } else {
                self.screen.below.clone()
            },
            foreground,
            background,
            cursor_color: colors.cursor.map_or(self.colors.cursor, rgb),
            cursor,
            below_cursor,
        };

        let mut rows = self.rows.update(&state)?;
        let mut reader = RowReader {
            cells: &mut self.cells,
            text: String::new(),
            columns: self.dimensions.columns,
            colors: &colors,
            theme: &self.colors,
            palette: self.text_palette.as_deref_mut(),
        };

        while let Some((y, row)) = rows.next_dirty() {
            if scrolling && let Some(previous) = self.screen.shifted_row(y, self.viewport_shift) {
                screen.set_row(y, height, Arc::clone(previous));
                continue;
            }

            let previous = screen.shifted_row(y, 0).map(AsRef::as_ref);
            let row = reader.read(row, previous)?;

            if previous != Some(&row) {
                screen.set_row(y, height, Arc::new(row));
            }
        }

        screen.extend_backgrounds(&self.screen);
        state.clean()?;
        Ok(screen)
    }
}

#[derive(Clone, Copy)]
struct Paint {
    fg: u32,
    bg: u32,
    cursor_fallback: u32,
    bold: bool,
    italic: bool,
    invisible: bool,
    decoration: Option<Decoration>,
}

impl Paint {
    const fn select(&mut self, colors: &theme::TerminalColors) {
        self.fg = colors.selection_foreground;
        self.bg = colors.selection_background;
        self.cursor_fallback = self.fg;
    }
}

// Style IDs are local to a page. Keep two styles for alternating highlights
// and discard them at the end of the row.
#[derive(Default)]
struct RowStyles<'palette> {
    palette: Option<&'palette mut TextPalette>,
    recent: [Option<(style::Id, Paint)>; 2],
    next: usize,
}

impl RowStyles<'_> {
    fn paint(
        &mut self,
        id: Option<style::Id>,
        cell: &CellIteration<'_>,
        colors: &Colors,
    ) -> Result<Paint> {
        if let Some((_, paint)) = self
            .recent
            .iter()
            .flatten()
            .find(|(key, _)| Some(*key) == id)
        {
            return Ok(*paint);
        }

        let style = cell.style()?;
        let mut fg =
            resolve(style.fg_color, &colors.palette).unwrap_or_else(|| rgb(colors.foreground));
        let mut bg = rgb(cell.bg_color()?.unwrap_or(colors.background));
        if style.inverse {
            mem::swap(&mut fg, &mut bg);
        }

        let mut cursor_fallback = fg;
        if let Some(palette) = &mut self.palette {
            let source = if style.inverse {
                style.bg_color
            } else {
                style.fg_color
            };
            if !matches!(source, StyleColor::None) && !style.invisible {
                fg = palette.match_text(fg, bg);
            }
        }

        if style.faint {
            fg = theme::faint(fg, bg);
            cursor_fallback = theme::faint(cursor_fallback, bg);
        }
        let paint = Paint {
            fg,
            bg,
            cursor_fallback,
            bold: style.bold,
            italic: style.italic,
            invisible: style.invisible,
            decoration: Decoration::from_style(style, &colors.palette),
        };
        if let Some(key) = id {
            self.recent[self.next] = Some((key, paint));
            self.next = 1 - self.next;
        }

        Ok(paint)
    }
}

struct RowFill {
    columns: u16,
    background: u32,
    covered: u16,
    first: u32,
    edge: u32,
}

impl RowFill {
    const fn new(columns: u16, background: u32) -> Self {
        Self {
            columns,
            background,
            covered: 0,
            first: background,
            edge: background,
        }
    }

    const fn record(&mut self, at: u16, width: u16, color: u32) {
        if at == 0 {
            self.first = color;
        }

        if at == self.covered && color != self.background && self.first == color {
            self.covered += width;
        }

        if at + width == self.columns {
            self.edge = color;
        }
    }
}

struct RowReader<'screen> {
    cells: &'screen mut CellIterator,
    text: String,
    columns: u16,
    colors: &'screen Colors,
    theme: &'screen theme::TerminalColors,
    palette: Option<&'screen mut TextPalette>,
}

impl RowReader<'_> {
    fn read(&mut self, row: &RowIteration<'_>, previous: Option<&Row>) -> Result<Row> {
        let mut spans = Vec::with_capacity(previous.map_or(0, |row| row.spans.len()));
        let background = rgb(self.colors.background);
        let mut fill = RowFill::new(self.columns, background);
        let mut pending: Option<Span<SmolStrBuilder>> = None;

        let selection = row.selection()?.map(|range| range.start_x..=range.end_x);
        let mut cells = self.cells.update(row)?;
        let text = &mut self.text;
        let mut styles = RowStyles {
            palette: self.palette.as_deref_mut(),
            ..RowStyles::default()
        };
        let mut x = 0;

        while let Some(cell) = cells.next() {
            let at = x;
            x += 1;
            let raw = cell.raw_cell()?;
            let wide = raw.wide()?;
            if matches!(wide, CellWide::SpacerTail | CellWide::SpacerHead) {
                continue;
            }

            let selected = selection.as_ref().is_some_and(|range| range.contains(&at));
            text.clear();
            let id = match raw.content_tag()? {
                CellContentTag::Codepoint => {
                    match raw.codepoint()? {
                        0 if !selected && !raw.has_styling()? => continue,
                        0 => {}
                        code => {
                            text.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                        }
                    }
                    Some(raw.style_id()?)
                }
                CellContentTag::CodepointGrapheme => {
                    cell.graphemes_utf8(text)?;
                    Some(raw.style_id()?)
                }
                // Erases store the background directly, outside the style.
                CellContentTag::BgColorPalette | CellContentTag::BgColorRgb => None,
            };

            let mut paint = styles.paint(id, cell, self.colors)?;
            let width = if wide == CellWide::Wide { 2 } else { 1 };
            fill.record(at, width, paint.bg);
            if selected {
                paint.select(self.theme);
            }
            if paint.invisible || text.starts_with('\u{10eeee}') {
                text.clear();
            }

            if text.is_empty() {
                if paint.bg == background && paint.decoration.is_none() {
                    continue;
                }

                text.push(' ');
            }

            let force_cell_width = width == 1 && text.chars().nth(1).is_none();
            if force_cell_width
                && let Some(last) = pending.as_mut()
                && last.force_cell_width
                && last.x + last.cells == at
                && last.decoration == paint.decoration
                && last.cursor_fallback == paint.cursor_fallback
                && (last.fg, last.bg, last.bold, last.italic)
                    == (paint.fg, paint.bg, paint.bold, paint.italic)
            {
                last.cells += 1;
                last.text.push_str(text);
                continue;
            }

            let mut span_text = SmolStrBuilder::new();
            span_text.push_str(text);
            if let Some(previous) = pending.replace(Span {
                x: at,
                cells: width,
                text: span_text,
                fg: paint.fg,
                cursor_fallback: paint.cursor_fallback,
                bg: paint.bg,
                bold: paint.bold,
                italic: paint.italic,
                decoration: paint.decoration,
                force_cell_width,
            }) {
                spans.push(previous.finish());
            }
        }

        if let Some(last) = pending {
            spans.push(last.finish());
        }

        if self.theme.auto_contrast {
            for span in &mut spans {
                span.apply_contrast();
            }
        }

        Ok(Row {
            spans: spans.into_boxed_slice(),
            edge_background: fill.edge,
            solid_background: fill.covered == self.columns,
            selected: selection.is_some(),
        })
    }
}

fn resolve(color: StyleColor, palette: &[RgbColor; 256]) -> Option<u32> {
    match color {
        StyleColor::None => None,
        StyleColor::Palette(i) => Some(rgb(palette[usize::from(i.0)])),
        StyleColor::Rgb(color) => Some(rgb(color)),
    }
}

const fn rgb(color: RgbColor) -> u32 {
    u32::from_be_bytes([0, color.r, color.g, color.b])
}

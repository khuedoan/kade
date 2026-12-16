//! Terminal state shared by the host, desktop, and rendering tests.

mod cell_size;
mod client;
mod cursor;
mod directory;
mod engine;
mod error;
mod find;
pub mod graphics;
mod input;
mod motion;
mod preview;
mod screen;
mod scrollback;
mod selection;
mod snapshot;
mod terminal_link;
mod text_palette;

pub use cell_size::CellSize;
pub use client::Update;
use cursor::CursorDefaults;
pub use directory::Directory;
pub use engine::{Engine, EngineEvent, PASTE_OVERHEAD};
use error::Result;
pub use error::{Error, ExportError};
use find::Find;
pub use find::{FindDirection, FindProgress};
use ghostty_vt::render::{CellIterator, ImageIterator, RenderState, RowIterator};
use ghostty_vt::terminal::{CursorStyle, Options, Terminal};
use ghostty_vt::terminfo;
pub use input::{Paste, PasteConfirmation, PasteDecision, WheelMode, single_char};
pub use kade_config::commands::ScrollbackAmount;
use kade_config::theme;
use kade_protocol::frame::FRAME_LIMIT;
pub use kade_protocol::terminal::GridSize;
pub use motion::{CharacterMotion, WordMotion};
pub use preview::PreviewCandidate;
pub use screen::{
    Decoration, FrameUpdate, Row, RowExtension, Screen, Span, Underline, UnderlineStyle,
    ViewportCursor,
};
pub use scrollback::ScrollbackEdge;
pub use selection::SelectionShape;
use selection::SelectionState;
use snapshot::TerminalState;
use std::sync::Arc;
use std::time::Instant;
pub use terminal_link::TerminalLink;
use text_palette::TextPalette;

/// Terminal capabilities for the same version of the engine that answers runtime queries.
pub fn terminfo_capabilities() -> impl Iterator<Item = &'static str> {
    terminfo::SOURCE.lines().skip(1)
}

/// A terminal replica with a shared render cache, scrollback, selection and search state.
pub struct Emulator {
    colors: theme::TerminalColors,
    text_palette: Option<Box<TextPalette>>,
    cursor_defaults: CursorDefaults,

    selection: SelectionState,
    find: Option<Find>,

    term: TerminalState,
    state: RenderState,
    rows: RowIterator,
    cells: CellIterator,
    images: ImageIterator,
    kitty_frame_due: Option<u64>,

    dimensions: GridSize,
    scroll_offset: f32,
    viewport_shift: isize,
    cell: CellSize,

    hold_until: Option<Instant>,
    screen: Arc<Screen>,
    dirty: bool,
    redraw: bool,

    program_name: Option<String>,
    program_padding: Option<u8>,
    header_color: Option<u32>,
    terminal_title: Option<String>,
    directory: Option<Directory>,
}

/// Host and client keep the same page budgets. A 64 MiB budget holds about
/// 96,000 plain 80-column lines. Ghostty allocates pages as the log grows.
const SCROLLBACK_BYTES: usize = 64 * 1024 * 1024;

/// Create a host terminal that can transfer an unfinished VT sequence in one frame.
///
/// # Errors
/// Returns a Ghostty error if allocation or configuration fails.
fn new_terminal(grid: GridSize) -> Result<Terminal> {
    let mut terminal = terminal_with_limits(grid)?;
    terminal.set_continuation_max_bytes(FRAME_LIMIT)?;
    Ok(terminal)
}

fn terminal_with_limits(grid: GridSize) -> Result<Terminal> {
    let mut terminal = Terminal::new(Options {
        cols: grid.columns,
        rows: grid.rows,
        max_scrollback: SCROLLBACK_BYTES,
    })?;
    terminal.set_scrollback_max_lines(Some(100_000))?;
    terminal.set_clipboard_write_max_bytes(Some(FRAME_LIMIT))?;

    // DECSCUSR can select any shape except a hollow block. This leaves each
    // screen's default identifiable even while the other screen is active.
    terminal.set_default_cursor_style(Some(CursorStyle::BlockHollow))?;

    graphics::configure(&mut terminal)?;

    Ok(terminal)
}

impl Emulator {
    /// Create an 80 by 24 terminal with the default theme.
    ///
    /// # Errors
    /// Fails if the terminal or its renderer cannot start with the default settings.
    pub fn try_new() -> Result<Self> {
        Self::with_colors(theme::TerminalColors::default())
    }

    /// Use the supplied colors for the initial screen and all restored screens.
    ///
    /// # Errors
    /// Fails if the terminal or its renderer cannot start with these colors.
    pub fn with_colors(colors: theme::TerminalColors) -> Result<Self> {
        Self::with_defaults(colors, CursorDefaults::default())
    }

    fn with_defaults(
        colors: theme::TerminalColors,
        mut cursor_defaults: CursorDefaults,
    ) -> Result<Self> {
        let mut term = terminal_with_limits(GridSize::INITIAL)?;
        text_palette::configure(&mut term, &colors)?;
        cursor_defaults.initialize(&mut term)?;

        Ok(Self {
            text_palette: TextPalette::for_theme(&colors),
            colors,
            cursor_defaults,

            selection: SelectionState::default(),
            find: None,

            term: TerminalState::Live(term),
            state: screen::render_state()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            images: ImageIterator::new()?,
            kitty_frame_due: None,

            dimensions: GridSize::INITIAL,
            scroll_offset: 0.,
            viewport_shift: 0,
            cell: CellSize::default(),

            hold_until: None,
            screen: Arc::default(),
            dirty: true,
            redraw: false,

            program_name: None,
            program_padding: None,
            header_color: None,
            terminal_title: None,
            directory: None,
        })
    }

    /// Repaint the current screen when the theme changes.
    ///
    /// # Errors
    /// Fails if the terminal cannot apply the new palette.
    pub fn set_colors(&mut self, colors: &theme::TerminalColors) -> Result<()> {
        if self.colors != *colors {
            text_palette::configure(self.term.get(), colors)?;
            self.text_palette = TextPalette::for_theme(colors);
            self.colors = colors.clone();
            self.redraw = true;
            self.dirty = true;
        }

        Ok(())
    }

    /// Keep the current pixel size when the window changes its grid.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot reflow the grid.
    pub fn resize(&mut self, grid: GridSize) -> Result<Option<GridSize>> {
        self.resize_with_cells(grid, self.cell)
    }

    /// Return the applied grid if the grid or cell pixels changed.
    /// A change to cell pixels alone still updates terminal size reports.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot allocate the new grid.
    pub fn resize_with_cells(
        &mut self,
        grid: GridSize,
        cell: CellSize,
    ) -> Result<Option<GridSize>> {
        let grid = grid.clamped();
        if self.dimensions == grid && self.cell == cell {
            return Ok(None);
        }

        cell.resize(self.term.get(), grid)?;
        self.dimensions = grid;
        self.cell = cell;
        self.dirty = true;

        Ok(Some(grid))
    }

    /// Current terminal size in columns and rows.
    #[must_use]
    pub const fn dimensions(&self) -> GridSize {
        self.dimensions
    }
}

#[cfg(test)]
mod tests;

//! Track the selection anchor while the viewport moves.

use crate::{Emulator, Result, TerminalLink, terminal_link};
use ghostty_vt::screen::{Screen, TrackedGridRef};
use ghostty_vt::selection::{
    FormatOptions, Order, SelectLineOptions, SelectWordOptions, Selection,
};
use ghostty_vt::terminal::{Point, PointCoordinate, PointSpace};

/// How to include cells between the selection anchor and the pointer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SelectionShape {
    /// Select consecutive cells in reading order.
    Character,
    /// Include the full logical lines at both ends.
    Line,
    /// Select a rectangle between the two cells.
    Block,
}

#[derive(Default)]
pub(super) struct SelectionState {
    anchor: Option<TrackedGridRef>,
    word_start: Option<Point>,
    file_link: Option<String>,
    pending: Option<FullSelection>,
}

enum FullSelection {
    Select,
    Copy,
}

impl Emulator {
    fn selection_point(&mut self, col: u16, row: u16) -> Result<Point> {
        let x = col.min(self.dimensions.columns - 1);
        let rows = self.visible_rows()?;
        let y = rows.start.saturating_add(u32::from(row)).min(rows.end - 1);
        Ok(Point::Screen(PointCoordinate { x, y }))
    }

    /// Anchor the selection at the cursor and reveal the old anchor. Return its viewport
    /// coordinates, or `None` if the terminal no longer has that cell.
    ///
    /// # Errors
    /// Fails if the terminal cannot locate or track an endpoint.
    pub fn swap_selection_ends(&mut self, column: u16, row: u16) -> Result<Option<(u16, u16)>> {
        let cursor = self.selection_point(column, row)?;
        let terminal = self.term.get();
        let Some(anchor) = self.selection.anchor.as_ref() else {
            return Ok(None);
        };
        let Some(anchor) = anchor.snapshot(terminal)? else {
            return Ok(None);
        };
        let Some(anchor) = terminal.point_from_grid_ref(&anchor, PointSpace::Screen)? else {
            return Ok(None);
        };

        let offset = terminal.scrollbar()?.offset;
        self.selection.anchor = Some(terminal.track_grid_ref(cursor)?);

        Ok(Some((
            anchor.x,
            self.reveal_copy_row(anchor.y.into(), offset),
        )))
    }

    /// Start a drag at a viewport cell. In word mode, select the word or path under the
    /// pointer.
    ///
    /// # Errors
    /// Fails if the terminal cannot track the anchor, read the word or set the selection.
    pub fn start_selection(&mut self, col: u16, row: u16, word: bool) -> Result<()> {
        self.selection = SelectionState::default();
        let point = self.selection_point(col, row)?;
        let file_link = match word.then(|| self.link_at(col, row)).flatten() {
            Some(TerminalLink::File(path)) => Some(path),
            _ => None,
        };

        let terminal = self.term.get();
        let anchor = terminal.track_grid_ref(point)?;

        let word = if word {
            let grid = terminal.grid_ref(point)?;
            let path_options = SelectWordOptions::new(grid.clone())
                .with_boundary_codepoints(&[' ', '\t', '"', '\'', '`', '<', '>', '|', '(', ')']);
            let mut path = terminal.select_word(path_options)?;

            if let Some(candidate) = &path {
                let format = FormatOptions::new()
                    .with_selection(candidate)
                    .with_unwrap(true);
                let text = terminal.format_selection_alloc(format)?;
                if !text
                    .as_deref()
                    .and_then(|bytes| str::from_utf8(bytes).ok())
                    .is_some_and(terminal_link::is_absolute_file_path)
                {
                    path = None;
                }
            }

            match path {
                Some(path) => Some(path),
                None => terminal.select_word(SelectWordOptions::new(grid))?,
            }
        } else {
            None
        };

        terminal.set_selection(word.as_ref())?;
        self.selection.anchor = Some(anchor);
        self.selection.file_link = file_link;
        self.selection.word_start = word.is_some().then_some(point);
        self.redraw = true;

        Ok(())
    }

    /// Extend a character selection to a viewport cell. Return whether the terminal applied it.
    ///
    /// # Errors
    /// Fails if the terminal cannot locate the cells or set the selection.
    pub fn extend_selection(&mut self, col: u16, row: u16) -> Result<bool> {
        self.extend_selection_as(col, row, SelectionShape::Character)
    }

    /// Extend the active drag with the given shape. An expired anchor leaves the selection
    /// unchanged.
    ///
    /// # Errors
    /// Fails if the terminal cannot read the endpoints, expand a line or set the selection.
    pub fn extend_selection_as(
        &mut self,
        col: u16,
        row: u16,
        shape: SelectionShape,
    ) -> Result<bool> {
        let point = self.selection_point(col, row)?;
        if self.selection.word_start == Some(point) {
            return Ok(false);
        }

        self.selection.word_start = None;
        self.selection.file_link = None;

        let terminal = self.term.get();
        if let Some(anchor) = self.selection.anchor.as_ref()
            && let Some(anchor) = anchor.snapshot(terminal)?
        {
            let end = terminal.grid_ref(point)?;
            let mut selection = Selection::new(anchor, end, shape == SelectionShape::Block);

            if shape == SelectionShape::Line {
                selection = selection.to_ordered(terminal, Order::Forward)?;

                // Keep indentation. The formatter removes padding on the right.
                let line = |point| {
                    terminal.select_line(SelectLineOptions::new(point).with_whitespace(&[]))
                };
                let start = line(selection.start())?;
                let end = line(selection.end())?;
                selection = Selection::new(
                    start.map_or_else(|| selection.start(), |line| line.start()),
                    end.map_or_else(|| selection.end(), |line| line.end()),
                    false,
                );
            }

            terminal.set_selection(Some(&selection))?;
            self.redraw = true;
            return Ok(true);
        }

        Ok(false)
    }

    /// Return whether the terminal reports an active selection.
    pub fn has_selection(&mut self) -> bool {
        self.term
            .get()
            .selection()
            .is_ok_and(|selection| selection.is_some())
    }

    /// Release the drag anchor and keep the selected text. Return whether a drag was active.
    pub fn finish_selection(&mut self) -> bool {
        self.selection.word_start = None;
        self.selection.anchor.take().is_some()
    }

    /// Cancel any pending copy and clear the selection. Return whether the highlight was
    /// present.
    ///
    /// # Errors
    /// Fails if the terminal cannot read or clear the selection.
    pub fn clear_selection(&mut self) -> Result<bool> {
        self.selection = SelectionState::default();
        let terminal = self.term.get();
        let selected = terminal.selection()?.is_some();
        if selected {
            terminal.set_selection(None)?;
            self.redraw = true;
        }

        Ok(selected)
    }

    /// Read the selected text with soft wraps joined and trailing whitespace trimmed.
    ///
    /// # Errors
    /// Fails if the terminal cannot format the selection.
    pub fn copy_selection(&mut self) -> Result<Option<String>> {
        if self.selection.pending.is_some() {
            return Ok(None);
        }

        let terminal = self.term.get();
        let copied = terminal
            .format_selection_alloc(FormatOptions::new().with_unwrap(true).with_trim(true))?;
        Ok(copied.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// Return the file link target or an absolute path selected as plain text.
    ///
    /// # Errors
    /// Fails if the terminal cannot format the selected text.
    pub fn selected_file_path(&mut self) -> Result<Option<String>> {
        if let Some(path) = &self.selection.file_link {
            return Ok(Some(path.clone()));
        }

        let terminal = self.term.get();
        let selected = terminal.format_selection_alloc(FormatOptions::new().with_unwrap(true))?;
        Ok(selected.as_deref().and_then(|bytes| {
            let path = str::from_utf8(bytes).ok()?;
            terminal_link::is_absolute_file_path(path).then(|| path.to_owned())
        }))
    }

    /// Select the full buffer. On the primary screen, include older rows when the host finishes
    /// sending history.
    ///
    /// # Errors
    /// Fails if the terminal cannot select the buffer or identify the active screen.
    pub fn select_all(&mut self) -> Result<()> {
        self.selection = SelectionState::default();
        let terminal = self.term.get();
        terminal.set_selection(terminal.select_all()?.as_ref())?;

        if terminal.active_screen()? == Screen::Primary && self.loading_history() {
            self.selection.pending = Some(FullSelection::Select);
        }

        self.redraw = true;
        Ok(())
    }

    /// Request a copy after Select All finishes loading history. Return false if there is no
    /// pending selection.
    pub const fn defer_copy(&mut self) -> bool {
        let Some(pending) = &mut self.selection.pending else {
            return false;
        };

        *pending = FullSelection::Copy;
        true
    }

    /// Return whether a copy is waiting for the rest of the history.
    #[must_use]
    pub const fn copy_pending(&self) -> bool {
        matches!(self.selection.pending, Some(FullSelection::Copy))
    }

    /// Cancel the clipboard request and keep the pending selection.
    pub const fn cancel_deferred_copy(&mut self) {
        if self.copy_pending() {
            self.selection.pending = Some(FullSelection::Select);
        }
    }

    pub(super) fn finish_history_selection(&mut self) -> Result<bool> {
        let Some(pending) = self.selection.pending.take() else {
            return Ok(false);
        };

        let terminal = self.term.get();
        if terminal.active_screen()? != Screen::Primary {
            return Ok(false);
        }

        let selection = match (terminal.select_all()?, terminal.selection()?) {
            (Some(all), Some(selected)) => Some(Selection::new(all.start(), selected.end(), false)),
            (all, _) => all,
        };
        terminal.set_selection(selection.as_ref())?;
        self.redraw = true;

        Ok(matches!(pending, FullSelection::Copy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GridSize;

    #[test]
    fn whole_lines_keep_indentation_in_both_directions() -> Result<()> {
        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize {
            columns: 12,
            rows: 4,
        })?;
        terminal.feed(b"  if x:\r\n    save(1, 2)\r\n  done");

        for (start, end) in [(0, 2), (2, 0)] {
            terminal.start_selection(3, start, false)?;
            terminal.extend_selection_as(1, end, SelectionShape::Line)?;
            assert_eq!(
                terminal.copy_selection()?.as_deref(),
                Some("  if x:\n    save(1, 2)")
            );
        }

        Ok(())
    }

    #[test]
    fn select_all_includes_rows_outside_the_viewport() -> Result<()> {
        let mut emulator = Emulator::try_new()?;
        emulator.resize(GridSize {
            columns: 20,
            rows: 2,
        })?;
        emulator.feed(b"oldest\r\nmiddle\r\nnewest");
        assert!(!emulator.screen()?.grid_text().contains("oldest"));

        emulator.select_all()?;
        assert_eq!(
            emulator.copy_selection()?.as_deref(),
            Some("oldest\nmiddle\nnewest")
        );

        Ok(())
    }

    #[test]
    fn select_and_copy_complex_terminal_text() -> Result<()> {
        let mut emulator = Emulator::try_new()?;
        emulator.feed("a 🐱 e\u{301} z".as_bytes());

        emulator.start_selection(2, 0, false)?;
        emulator.extend_selection(5, 0)?;
        assert_eq!(emulator.copy_selection()?.as_deref(), Some("🐱 e\u{301}"));
        let selection = emulator.colors.selection_background;
        assert!(emulator.screen()?.spans().any(|span| span.bg == selection));

        emulator.clear_selection()?;
        assert_eq!(emulator.copy_selection()?, None);

        Ok(())
    }

    #[test]
    fn a_file_action_requires_one_selected_absolute_file_path() -> Result<()> {
        for (text, path) in [
            ("/tmp/build's report.txt", Some("/tmp/build's report.txt")),
            ("~/report.txt", None),
            ("/tmp/", None),
            ("/tmp/..", None),
            ("/tmp/one\r\n/tmp/two", None),
        ] {
            let mut emulator = Emulator::try_new()?;
            emulator.feed(text.as_bytes());
            emulator.select_all()?;
            assert_eq!(emulator.selected_file_path()?.as_deref(), path, "{text:?}");
        }

        Ok(())
    }

    #[test]
    fn a_selected_file_path_keeps_explicit_trailing_space() -> Result<()> {
        let mut emulator = Emulator::try_new()?;
        let path = "/tmp/report.txt ";
        emulator.feed(path.as_bytes());

        emulator.start_selection(0, 0, false)?;
        emulator.extend_selection(15, 0)?;
        assert_eq!(emulator.selected_file_path()?.as_deref(), Some(path));
        Ok(())
    }

    #[test]
    fn selecting_a_word_inside_an_absolute_path_keeps_the_path() -> Result<()> {
        let mut emulator = Emulator::try_new()?;
        emulator.feed(b"Saved to /tmp/build/report.txt");

        for column in [9, 10, 13, 20, 28] {
            emulator.start_selection(column, 0, true)?;
            assert_eq!(
                emulator.selected_file_path()?.as_deref(),
                Some("/tmp/build/report.txt"),
            );
        }

        emulator.start_selection(1, 0, true)?;
        assert_eq!(emulator.copy_selection()?.as_deref(), Some("Saved"));

        Ok(())
    }

    #[test]
    fn stationary_selection_events_keep_the_whole_word() -> Result<()> {
        let mut emulator = Emulator::try_new()?;
        emulator.feed(b"/tmp/build/report.txt");

        emulator.start_selection(0, 0, true)?;
        assert!(!emulator.extend_selection(0, 0)?);
        assert_eq!(
            emulator.selected_file_path()?.as_deref(),
            Some("/tmp/build/report.txt"),
        );

        assert!(emulator.extend_selection(3, 0)?);
        assert_eq!(emulator.copy_selection()?.as_deref(), Some("/tmp"));

        Ok(())
    }
}

//! Make the live screen available as soon as the snapshot prefix is complete.

use crate::directory::Directory;
use crate::{
    CellSize, Emulator, Error, GridSize, Result, SelectionState, graphics, screen, text_palette,
};
use ghostty_vt::snapshot;
use ghostty_vt::terminal::Terminal;
use kade_protocol::frame::FRAME_LIMIT;
use kade_protocol::terminal::{self, SnapshotMarker};
use std::cell::RefCell;
use std::io::{self, Cursor, Read};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Default)]
struct SnapshotInput(Rc<RefCell<Cursor<Vec<u8>>>>);

impl Read for SnapshotInput {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.borrow_mut().read(bytes)
    }
}

pub(super) struct SnapshotRestore {
    decoder: Option<snapshot::Decoder<'static>>,
    input: SnapshotInput,
}

pub(super) enum TerminalState {
    Live(Terminal),
    Restoring(SnapshotRestore),
}

impl TerminalState {
    pub(super) fn get(&mut self) -> &mut Terminal {
        match self {
            Self::Live(terminal) => terminal,
            Self::Restoring(restore) => restore
                .decoder
                .as_mut()
                .and_then(snapshot::Decoder::terminal_mut)
                .expect("valid snapshot prefix"),
        }
    }
}

impl Emulator {
    /// Return whether the live grid is available while older rows are still arriving.
    #[must_use]
    pub const fn loading_history(&self) -> bool {
        matches!(self.term, TerminalState::Restoring(_))
    }

    pub(super) fn apply_snapshot(&mut self, marker: SnapshotMarker, bytes: Vec<u8>) -> Result<()> {
        match marker {
            SnapshotMarker::Screen => self.restore_snapshot(bytes),
            SnapshotMarker::History | SnapshotMarker::End => {
                self.restore_history(bytes, marker == SnapshotMarker::End)
            }
            SnapshotMarker::ReplayReady => Ok(()),
        }
    }

    fn restore_snapshot(&mut self, bytes: Vec<u8>) -> Result<()> {
        let cursor = terminal::uses_default_cursor(&bytes);
        let input = SnapshotInput::default();
        *input.0.borrow_mut() = Cursor::new(bytes);

        let mut decoder = snapshot::Decoder::new(input.clone())?;
        decoder.set_max_continuation_bytes(FRAME_LIMIT)?;
        let terminal = decoder.ready()?;
        graphics::configure(terminal)?;
        text_palette::configure(terminal, &self.colors)?;

        let grid = GridSize {
            columns: terminal.cols()?,
            rows: terminal.rows()?,
        };
        let cell = CellSize::from_grid((terminal.width_px()?, terminal.height_px()?), grid)?;
        let mut state = screen::render_state()?;
        self.cursor_defaults.restore(terminal, &mut state, cursor)?;

        self.terminal_title = terminal.title().ok().and_then(terminal::display_title);
        self.directory = terminal.pwd().ok().and_then(Directory::parse);
        self.dimensions = grid;
        self.scroll_offset = 0.;
        self.cell = cell;
        self.selection = SelectionState::default();
        self.find = self.rebind_find(terminal)?;

        self.term = TerminalState::Restoring(SnapshotRestore {
            decoder: Some(decoder),
            input,
        });
        self.state = state;
        self.screen = Arc::default();
        self.redraw = true;
        self.dirty = true;

        Ok(())
    }

    fn restore_history(&mut self, bytes: Vec<u8>, finish: bool) -> Result<()> {
        let TerminalState::Restoring(restore) = &mut self.term else {
            return Err(Error::History);
        };

        *restore.input.0.borrow_mut() = Cursor::new(bytes);
        let decoder = restore.decoder.as_mut().expect("active snapshot decoder");
        if decoder.next_page()?.is_none() != finish {
            return Err(Error::Snapshot);
        }

        if finish {
            let terminal = restore
                .decoder
                .take()
                .and_then(snapshot::Decoder::into_terminal)
                .expect("ready snapshot owns the terminal");
            self.term = TerminalState::Live(terminal);

            if let Some(find) = &mut self.find {
                find.refresh = true;
            }
        }

        self.dirty = true;
        Ok(())
    }
}

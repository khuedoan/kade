use crate::directory::Directory;
use crate::{CellSize, Emulator, Error, Result, engine};
use ghostty_vt::screen::Screen;
use ghostty_vt::terminal::{Event as VtEvent, Mode};
use kade_protocol::terminal::{self, ControlState, Event, ProgramStatus, SnapshotMarker};
use std::time::Instant;

/// The client action after the emulator consumes one host record.
pub enum Update {
    /// Refresh the frame. Only a standalone emulator returns these replies to the program.
    Paint(Vec<u8>),
    /// The current screen is ready after a snapshot or resume.
    Ready,
    /// The initial byte replay finished without a screen snapshot.
    ReplayReady,
    /// All older rows have arrived.
    HistoryComplete {
        /// Copy the completed selection once if the user requested it.
        copy: bool,
    },
    /// The focused viewer may copy this text to the system clipboard.
    ClipboardWrite(String),
    /// The foreground program or its presentation settings changed.
    Program(ProgramStatus),
    /// The pane controller or its waiting list changed.
    Control(ControlState),
    /// Only the size claim changed.
    SizeControl(ControlState),
    /// The host could not encode this input in the current mode.
    InputRejected,
    /// The terminal program exited.
    Exited,
}

#[derive(Clone, Copy)]
enum Change<'a> {
    Live(&'a [u8]),
    Replay(&'a [u8]),
    Resized,
}

impl Emulator {
    /// Process terminal bytes and return any bytes to send back to the program.
    pub fn feed(&mut self, data: &[u8]) -> Vec<u8> {
        self.output(Change::Live(data))
    }

    fn output(&mut self, change: Change<'_>) -> Vec<u8> {
        if let Change::Live(data) | Change::Replay(data) = change {
            if let Some(find) = &mut self.find {
                find.refresh = true;
            }
            self.dirty = true;
            self.term.get().vt_write(data);
        }
        let events = engine::events(self.term.get());
        let mut output = Vec::new();
        for event in events {
            match event {
                VtEvent::PtyWrite(_) if matches!(change, Change::Replay(_)) => {}
                VtEvent::PtyWrite(bytes) => output.extend(bytes),
                // Ghostty reports transitions only. A new begin supersedes the
                // old deadline even when one read contains both end and begin.
                VtEvent::RenderHold(true) => self.hold_until = None,
                VtEvent::PwdChanged(value) => {
                    self.directory = Directory::parse(&value);
                }
                VtEvent::TitleChanged(title) => {
                    self.terminal_title = terminal::display_title(&title);
                }
                _ => {}
            }
        }

        // A full VT reset clears the working directory without a PwdChanged event.
        if self.directory.is_some() && self.reported_directory().is_none() {
            self.directory = None;
        }

        output
    }

    /// The alternate screen needs a program redraw after a resize. Only the
    /// primary screen reflows its rows automatically.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot report the active screen.
    pub fn alternate_screen(&mut self) -> Result<bool> {
        Ok(self.term.get().active_screen()? == Screen::Alternate)
    }

    /// Return whether the program is still writing a synchronized update.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot report mode 2026.
    pub fn synchronized_output(&mut self) -> Result<bool> {
        Ok(self.term.get().mode(Mode::SYNC_OUTPUT)?)
    }

    /// Release a synchronized update if the program did not send its end marker.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot reset mode 2026.
    pub fn expire_render_hold(&mut self) -> Result<()> {
        self.term.get().set_mode(Mode::SYNC_OUTPUT, false)?;
        Ok(())
    }

    /// Return the padding requested by the foreground program in logical pixels.
    pub fn program_padding(&self) -> Option<f32> {
        self.program_padding.map(f32::from)
    }

    /// Return the RGB header background requested by the foreground program.
    #[must_use]
    pub const fn header_color(&self) -> Option<u32> {
        self.header_color
    }

    /// Prefer the foreground program name and fall back to the terminal title.
    #[must_use]
    pub fn pane_name(&self) -> Option<&str> {
        self.program_name
            .as_deref()
            .or_else(|| self.terminal_title())
    }

    /// Read the most recent working directory reported by the shell through OSC 7.
    pub fn reported_directory(&mut self) -> Option<&str> {
        self.term.get().pwd().ok().filter(|path| !path.is_empty())
    }

    /// Return the sanitized title supplied by the terminal program.
    #[must_use]
    pub fn terminal_title(&self) -> Option<&str> {
        self.terminal_title.as_deref()
    }

    /// Apply one record to the current terminal, including during history restore.
    ///
    /// # Errors
    /// Returns an error for an invalid snapshot or a failed resize or reset.
    pub fn apply(&mut self, event: Event) -> Result<Update> {
        let update = match event {
            Event::Output(bytes) => Update::Paint(self.output(Change::Live(&bytes))),
            Event::Released => {
                self.expire_render_hold()?;
                Update::Paint(Vec::new())
            }
            Event::Replay(bytes) => Update::Paint(self.output(Change::Replay(&bytes))),
            Event::Resized(grid) => {
                let (width, height) = grid.cells();
                let cells = CellSize::new(width, height).ok_or(Error::CellSize)?;
                self.resize_with_cells(grid.into(), cells)?;
                Update::Paint(self.output(Change::Resized))
            }

            Event::Snapshot(marker, bytes) => {
                self.apply_snapshot(marker, bytes)?;
                match marker {
                    SnapshotMarker::Screen => Update::Ready,
                    SnapshotMarker::History => Update::Paint(Vec::new()),
                    SnapshotMarker::End => Update::HistoryComplete {
                        copy: self.finish_history_selection()?,
                    },
                    SnapshotMarker::ReplayReady => Update::ReplayReady,
                }
            }

            Event::Program(status) => {
                self.program_name = status.program_name();
                self.program_padding = status.padding();
                self.header_color = status.header_color();
                Update::Program(status)
            }
            Event::ClipboardWrite(text) => Update::ClipboardWrite(text),
            Event::Exited => Update::Exited,
            Event::InputRejected => Update::InputRejected,
            Event::SizeControl(state) => Update::SizeControl(state),
            Event::Control(state) => Update::Control(state),
            Event::Resumed => {
                self.redraw = true;
                Update::Ready
            }

            Event::Reset => {
                let mut fresh = Self::with_defaults(self.colors.clone(), self.cursor_defaults)?;
                fresh.resize_with_cells(self.dimensions, self.cell)?;
                fresh.find = self.rebind_find(fresh.term.get())?;

                *self = fresh;
                Update::Paint(Vec::new())
            }
        };
        self.observe_hold(Instant::now())?;
        Ok(update)
    }
}

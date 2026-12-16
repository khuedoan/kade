//! The PTY owner applies output and completed resizes without a display or keyboard.

mod export;
mod history;

use crate::input::{encode_commit, encode_key, encode_mouse, wheel_mode};
use crate::{CellSize, GridSize, Result, new_terminal};
use ghostty_vt::paste;
use ghostty_vt::terminal::{ClipboardLocation, Event, Mode, ProgressState, Terminal};
use kade_config::key::{self, Modifiers};
use kade_protocol::api::activity::TerminalProgress;
use kade_protocol::frame::FRAME_LIMIT;
use kade_protocol::terminal::{Intent, KeyAction, KeyEvent, TerminalNotice};

pub(super) fn input(terminal: &Terminal, bytes: Vec<u8>) -> Result<Vec<u8>> {
    Ok(if terminal.mode(Mode::LINEFEED)? {
        crlf(bytes)
    } else {
        bytes
    })
}

pub(super) fn events(terminal: &mut Terminal) -> impl Iterator<Item = Event> + use<'_> {
    let linefeed = terminal.mode(Mode::LINEFEED).unwrap_or(false);
    terminal.events().map(move |event| match event {
        Event::PtyWrite(bytes) if linefeed => Event::PtyWrite(crlf(bytes)),
        other => other,
    })
}

fn crlf(bytes: Vec<u8>) -> Vec<u8> {
    if !bytes.contains(&b'\r') {
        return bytes;
    }
    let mut converted = Vec::with_capacity(bytes.len() + 1);
    for byte in bytes {
        converted.push(byte);
        if byte == b'\r' {
            converted.push(b'\n');
        }
    }
    converted
}

/// Effects for the PTY owner, in the order they occurred.
pub enum EngineEvent {
    /// Write these bytes to the child.
    Reply(Vec<u8>),
    /// Start or end a synchronized update.
    RenderHold(bool),
    /// A program wrote text to the system clipboard.
    ClipboardWrite(String),
    /// The program rang the terminal bell.
    Bell,
    /// The program sent a live desktop notification.
    Notice(TerminalNotice),
    /// An OSC 9;4 update, or removal of a previous indication.
    Progress(Option<TerminalProgress>),
    /// The program changed its title.
    Title(String),
    /// The shell reported a working directory.
    Directory(String),
}

/// A running terminal. Only its owner can advance the emulation state.
pub struct Engine {
    inner: Terminal,
    has_directory: bool,
}

impl Engine {
    /// Set pixel dimensions before the first PTY record.
    ///
    /// # Errors
    /// Returns the emulator's allocation or resize error.
    pub fn try_new(grid: GridSize, cells: CellSize) -> Result<Self> {
        let mut engine = Self {
            inner: new_terminal(grid)?,
            has_directory: false,
        };
        drop(engine.resize(grid, cells)?);
        Ok(engine)
    }

    /// Use the child's actual TERM value when replying to `XTGETTCAP` name queries.
    ///
    /// # Errors
    /// The engine rejects names longer than 128 bytes.
    pub fn set_terminfo_name(&mut self, name: &str) -> Result<()> {
        self.inner.set_terminfo_name(Some(name))?;
        Ok(())
    }

    /// True while the application is writing a synchronized update.
    #[must_use]
    pub fn holds_output(&self) -> bool {
        self.inner.mode(Mode::SYNC_OUTPUT).unwrap_or(false)
    }

    /// True if the program requested focus change reports.
    #[must_use]
    pub fn reports_focus(&self) -> bool {
        self.inner.mode(Mode::FOCUS_EVENT).unwrap_or(false)
    }

    /// True if the program requested in-band size reports.
    #[must_use]
    pub fn reports_size(&self) -> bool {
        self.inner.mode(Mode::IN_BAND_RESIZE).unwrap_or(false)
    }

    /// Release a hold at EOF or timeout without interrupting a partial escape sequence.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot clear mode 2026.
    pub fn release_output(&mut self) -> Result<()> {
        self.inner.set_mode(Mode::SYNC_OUTPUT, false)?;
        Ok(())
    }

    /// Apply one output record and drain its replies and notifications in order.
    pub fn feed(&mut self, bytes: &[u8]) -> impl Iterator<Item = EngineEvent> + use<'_> {
        self.inner.vt_write(bytes);
        // A full VT reset can clear OSC 7 without a directory event.
        let has_directory = self.inner.pwd().is_ok_and(|path| !path.is_empty());
        let cleared = self.has_directory && !has_directory;
        self.has_directory = has_directory;
        events(&mut self.inner)
            .filter_map(move |event| match event {
                Event::PtyWrite(reply) => Some(EngineEvent::Reply(reply)),
                Event::RenderHold(hold) => Some(EngineEvent::RenderHold(hold)),
                Event::Bell => Some(EngineEvent::Bell),
                Event::ClipboardWrite(write) if write.location == ClipboardLocation::Standard => {
                    let content = write.contents.into_iter().find(|item| {
                        item.mime.split(';').next() == Some("text/plain")
                            && !item.data.is_empty()
                            && item.data.len() <= FRAME_LIMIT
                    })?;
                    String::from_utf8(content.data)
                        .ok()
                        .map(EngineEvent::ClipboardWrite)
                }
                Event::DesktopNotification { title, body } => {
                    TerminalNotice::from_text(&title, &body).map(EngineEvent::Notice)
                }
                Event::ProgressReport { state, progress } => {
                    let value = progress.filter(|&n| n <= 100);
                    Some(EngineEvent::Progress(match state {
                        ProgressState::Remove => None,
                        ProgressState::Set => Some(
                            value
                                .map_or(TerminalProgress::Indeterminate, TerminalProgress::Running),
                        ),
                        ProgressState::Indeterminate => Some(TerminalProgress::Indeterminate),
                        ProgressState::Error => Some(TerminalProgress::Failed(value)),
                        ProgressState::Pause => Some(TerminalProgress::Paused(value)),
                    }))
                }
                Event::TitleChanged(title) => Some(EngineEvent::Title(title)),
                Event::PwdChanged(pwd) if has_directory => Some(EngineEvent::Directory(pwd)),
                _ => None,
            })
            .chain(cleared.then(|| EngineEvent::Directory(String::new())))
    }

    /// Return the replies from this resize before another record can be applied.
    ///
    /// # Errors
    /// Returns the emulator's resize error.
    pub fn resize(
        &mut self,
        grid: GridSize,
        cells: CellSize,
    ) -> Result<impl Iterator<Item = Vec<u8>> + use<'_>> {
        cells.resize(&mut self.inner, grid)?;
        Ok(events(&mut self.inner).filter_map(|event| match event {
            Event::PtyWrite(bytes) => Some(bytes),
            _ => None,
        }))
    }

    /// Encode a single key using the program's current keyboard modes.
    ///
    /// # Errors
    /// Fails if the key cannot be represented or the terminal cannot report its modes.
    pub fn encode_key(&self, key: &KeyEvent) -> Result<Vec<u8>> {
        encode_key(&self.inner, key)
    }

    /// Encode input just before admission to the PTY queue.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot read its modes or encode the input.
    pub fn admit(&self, intent: Intent) -> Result<Option<Vec<u8>>> {
        let terminal = &self.inner;
        match intent {
            Intent::Stage { .. } | Intent::Confirm(_) => Ok(None),
            Intent::Key(key) => self.encode_key(&key).map(Some),
            Intent::Text(text) => encode_commit(terminal, &text).map(Some),
            Intent::Mouse {
                action,
                position,
                modifiers,
            } => encode_mouse(terminal, action, position, modifiers).map(Some),
            Intent::ScrollArrows(lines) => {
                if wheel_mode(terminal)? != Some(crate::WheelMode::Arrows) {
                    return Ok(Some(Vec::new()));
                }
                let name = if lines < 0 { "up" } else { "down" };
                let key = key::event(name, Modifiers::empty(), KeyAction::Press, None);
                Ok(Some(
                    self.encode_key(&key)?
                        .repeat(lines.unsigned_abs().min(64) as usize),
                ))
            }
            Intent::Paste { text, approved } => {
                let bracketed = terminal.mode(Mode::BRACKETED_PASTE)?;
                if needs_confirmation(&text, bracketed, approved) {
                    return Ok(None);
                }
                encode_paste(terminal, text.into_bytes(), bracketed).map(Some)
            }
        }
    }
}

const PASTE_END: &str = "\x1b[201~";
/// Extra bytes for the bracketed paste start and end sequences.
pub const PASTE_OVERHEAD: usize = "\x1b[200~".len() + PASTE_END.len();

pub(super) fn encode_paste(
    terminal: &Terminal,
    mut data: Vec<u8>,
    bracketed: bool,
) -> Result<Vec<u8>> {
    let mut bytes = vec![0; data.len() + PASTE_OVERHEAD];
    let len = paste::encode(&mut data, bracketed, &mut bytes)?;
    bytes.truncate(len);
    input(terminal, bytes)
}

pub(super) fn needs_confirmation(text: &str, bracketed: bool, approved: Option<bool>) -> bool {
    let risky = text.contains(PASTE_END) || !bracketed && text.contains(['\r', '\n']);
    risky && approved != Some(bracketed)
}

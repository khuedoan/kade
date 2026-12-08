use super::{CONTROL_CLAIM, Claim, FOCUS_REPORT, GridSize};
use crate::frame::{self, FRAME_LIMIT};
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use strum::{EnumString, VariantNames};

/// Part of a keystroke to encode for the running program.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(EnumString, VariantNames, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[strum(serialize_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum KeyAction {
    /// Initial key down.
    Press,
    /// Key up.
    Release,
    /// Another event while the key stays down.
    Repeat,
}

/// A key and its layout data, before terminal mode encoding.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Serialize, Deserialize)]
pub struct KeyEvent {
    /// Name or character to send.
    pub key: String,
    /// Bit mask of active modifier keys.
    pub modifiers: u8,
    /// Event to send for this key.
    pub action: KeyAction,
    /// Modifiers the keyboard layout used to produce the text.
    pub consumed_modifiers: u8,
    /// Whether an input method is composing text.
    pub composing: bool,
    /// Character before applying modifiers, when available.
    pub unshifted: Option<char>,
    /// Text produced by the keyboard layout.
    pub text: Option<String>,
}

/// Physical button held by the viewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseButton {
    /// Primary button.
    Left,
    /// Wheel button.
    Middle,
    /// Secondary button.
    Right,
}

/// Pointer action before terminal mode encoding.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum MouseAction {
    /// Start a drag.
    Press(MouseButton),
    /// End a drag.
    Release(MouseButton),
    /// Drag or move without a button.
    Motion(Option<MouseButton>),
    /// Signed wheel steps. Negative values scroll up.
    Wheel(i32),
}

/// Input whose encoding depends on terminal modes at admission.
#[derive(Debug, Serialize, Deserialize)]
pub enum Intent {
    /// Press, repeat or release a key.
    Key(KeyEvent),
    /// Text committed by an input method without a physical key.
    Text(String),
    /// Pointer event in fractional grid coordinates.
    Mouse {
        /// Action and button state.
        action: MouseAction,
        /// Zero-based column and row.
        position: (f32, f32),
        /// Mask of held modifier keys.
        modifiers: u8,
    },
    /// Alternate-screen wheel steps. Negative values scroll up.
    ScrollArrows(i32),
    /// Original clipboard text and the mode in which the user approved it.
    Paste {
        /// Original clipboard text.
        text: String,
        /// Bracketed paste mode at confirmation, if the user approved this text.
        #[serde(skip)]
        approved: Option<bool>,
    },
    /// Retain one pending paste on this stream until its confirmation arrives.
    Stage {
        /// Unique within the ordered input stream.
        number: u64,
        /// Original clipboard contents.
        text: String,
        /// Bracketed mode shown at confirmation.
        bracketed: bool,
    },
    /// Consume the pending paste without accepting replacement text or mode.
    Confirm(u64),
}

/// A typed command and the number of live changes already applied on this attachment.
/// The attachment itself identifies the view. A reconnect opens a new stream.
///
/// ```compile_fail,E0382
/// use kade_protocol::terminal::{Input, ViewInput};
/// fn replay(input: ViewInput) {
///     let _first = Input::Intent(input);
///     let _second = Input::Intent(input);
/// }
/// ```
#[derive(Debug, Serialize, Deserialize)]
pub struct ViewInput {
    /// Output, resize and release events since the opening boundary.
    pub applied: u64,
    /// Input to encode in the host's current modes.
    pub intent: Intent,
}

impl From<Intent> for ViewInput {
    fn from(intent: Intent) -> Self {
        Self { applied: 0, intent }
    }
}

/// Messages that a viewer can send to an attached terminal.
pub enum Input {
    /// Send bytes without changing focus.
    Bytes(Vec<u8>),
    /// Request focus before sending user input.
    UserBytes(Vec<u8>),
    /// Input that the host encodes with the current terminal modes.
    Intent(ViewInput),
    /// Report terminal focus without requesting control of the pane.
    FocusReport(bool),

    /// Request, take or release size authority independently of terminal input.
    ClaimSize(Claim),
    /// Use this grid when controlling input or viewing an unowned split.
    Fit(super::Geometry),
    /// Report a grid without changing size ownership.
    Resize(super::Geometry),
    /// Request automatic control of the pane.
    Focus,
    /// Change a claim using the same client key across connections.
    ClaimControl(Claim, [u8; 16]),
    /// Acknowledge that the viewer applied the snapshot.
    SnapshotApplied,
    /// Report progress on this attachment without requesting control.
    Progress(u64),
}

impl Input {
    /// The key event in this input, if any.
    #[must_use]
    pub const fn key_event(&self) -> Option<&KeyEvent> {
        match self {
            Self::Intent(ViewInput {
                intent: Intent::Key(event),
                ..
            }) => Some(event),
            _ => None,
        }
    }

    /// Whether to request pane control before writing this input.
    #[must_use]
    pub const fn requests_focus(&self) -> bool {
        match self {
            Self::Intent(ViewInput {
                intent:
                    Intent::Mouse {
                        action: MouseAction::Motion(None),
                        ..
                    },
                ..
            }) => false,
            Self::Intent(_) => {
                !matches!(self.key_event(), Some(key) if matches!(key.action, KeyAction::Release))
            }
            Self::UserBytes(_) => true,
            _ => false,
        }
    }

    /// Check the message limit before queuing a paste or requesting focus.
    ///
    /// # Errors
    /// Reject a paste whose wire representation exceeds the message limit.
    pub fn clipboard(text: String, approved: Option<bool>) -> io::Result<Self> {
        let intent = ViewInput {
            applied: u64::MAX,
            intent: Intent::Stage {
                number: u64::MAX,
                text,
                bracketed: false,
            },
        };
        if serde_json::to_vec(&intent)?.len() > frame::MAX_MESSAGE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Paste exceeds the 2 MiB message limit",
            ));
        }
        let Intent::Stage { text, .. } = intent.intent else {
            unreachable!()
        };
        Ok(Self::Intent(Intent::Paste { text, approved }.into()))
    }

    /// Write one input, splitting long byte sequences at the frame limit.
    ///
    /// # Errors
    /// Returns an error if a frame exceeds the limit or the stream write fails.
    pub fn write(self, output: &mut dyn Write) -> io::Result<()> {
        if self.requests_focus() {
            frame::write_frame(output, b'f', &[])?;
        }
        match self {
            Self::Intent(view) => view.write(output),
            Self::UserBytes(bytes) | Self::Bytes(bytes) => bytes
                .chunks(FRAME_LIMIT)
                .try_for_each(|part| frame::write_frame(output, b'i', part)),
            Self::FocusReport(focused) => {
                frame::write_frame(output, FOCUS_REPORT, &[u8::from(focused)])
            }

            Self::Focus => frame::write_frame(output, b'f', &[]),
            Self::ClaimControl(claim, key) => {
                let mut data = [0; 17];
                data[0] = claim as u8;
                data[1..].copy_from_slice(&key);
                frame::write_frame(output, CONTROL_CLAIM, &data)
            }
            Self::Progress(applied) => {
                frame::write_frame(output, super::VIEW_PROGRESS, &applied.to_be_bytes())
            }
            Self::SnapshotApplied => frame::write_frame(output, b'g', &[]),
            Self::ClaimSize(claim) => frame::write_frame(output, super::SIZE_CLAIM, &[claim as u8]),
            Self::Fit(grid) => frame::write_frame(output, super::FIT, &GridSize::encode(grid)),
            Self::Resize(grid) => frame::write_frame(output, b's', &GridSize::encode(grid)),
        }
    }
}

impl ViewInput {
    fn write(self, output: &mut dyn Write) -> io::Result<()> {
        let send = |out: &mut dyn Write, message: Self| {
            let data = serde_json::to_vec(&message)?;
            frame::write_message(out, super::INTENT, &data)
        };
        if let Intent::Paste {
            text,
            approved: Some(bracketed),
        } = self.intent
        {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let number = NEXT
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .map_err(|_| io::Error::other("Paste sequence exhausted"))?;
            send(
                output,
                Self {
                    applied: self.applied,
                    intent: Intent::Stage {
                        number,
                        text,
                        bracketed,
                    },
                },
            )?;
            return send(
                output,
                Self {
                    applied: self.applied,
                    intent: Intent::Confirm(number),
                },
            );
        }
        send(output, self)
    }
}

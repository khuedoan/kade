//! Encode keyboard, pointer and paste input using the live terminal modes.

use crate::{CellSize, Emulator, Error, GridSize, Result, engine};
use ghostty_vt::screen::Screen;
use ghostty_vt::terminal::{Mode, Terminal};
use ghostty_vt::{key, mouse};
use kade_config::key::{self as key_name, Modifiers};
use kade_protocol::terminal::{Input, KeyAction, KeyEvent, MouseAction, MouseButton};

/// How a foreground program receives wheel movement.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WheelMode {
    /// Report wheel buttons using the program's mouse tracking mode.
    Mouse,
    /// Send arrow keys when the alternate screen requests alternate scrolling.
    Arrows,
}

fn pixel(position: f32, extent: u16, count: u16) -> f32 {
    let cell = f32::from(extent);
    let limit = f32::from(count) * cell;
    (position * cell).clamp(0., (limit - 1.).min(limit.next_down()))
}

/// A clipboard request or the user's answer to one prompt.
pub enum Paste {
    /// New clipboard contents.
    Text(String),
    /// Accept the exact text and mode that raised the prompt.
    Confirmed(PasteConfirmation),
}

/// A single-use approval request. Only the terminal can create one.
pub struct PasteConfirmation {
    text: String,
    bracketed: bool,
}

/// The result of checking clipboard text against the current terminal mode.
pub enum PasteDecision {
    /// The host can encode this text.
    Write(Input),
    /// Ask the user before sending any bytes.
    Confirm(PasteConfirmation),
}

impl Emulator {
    fn bracketed_paste(&mut self) -> Result<bool> {
        Ok(self.term.get().mode(Mode::BRACKETED_PASTE)?)
    }

    /// Recheck the mode on each submission, including after confirmation.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot read its mode or the text is too long.
    pub fn clipboard_paste(&mut self, request: Paste) -> Result<PasteDecision> {
        let (text, approved) = match request {
            Paste::Text(text) => (text, None),
            Paste::Confirmed(prompt) => (prompt.text, Some(prompt.bracketed)),
        };
        let bracketed = self.bracketed_paste()?;
        if engine::needs_confirmation(&text, bracketed, approved) {
            return Ok(PasteDecision::Confirm(PasteConfirmation {
                text,
                bracketed,
            }));
        }
        Ok(PasteDecision::Write(Input::clipboard(text, approved)?))
    }

    /// Encode text in the current paste mode after any required confirmation.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot read its mode or encode the text.
    pub fn paste(&mut self, text: &str) -> Result<Vec<u8>> {
        let bracketed = self.bracketed_paste()?;
        engine::encode_paste(self.term.get(), text.as_bytes().to_vec(), bracketed)
    }

    /// Quote individual POSIX shell arguments, including embedded single quotes.
    ///
    /// # Errors
    /// Rejects an empty list, an empty path or a control character in any path.
    pub fn quote_file_paths(paths: &[String]) -> Result<String> {
        if paths.is_empty()
            || paths
                .iter()
                .any(|path| path.is_empty() || path.chars().any(char::is_control))
        {
            return Err(Error::FilePath);
        }

        let quoted = paths
            .iter()
            .map(|path| format!("'{}'", path.replace('\'', "'\\''")))
            .collect::<Vec<_>>();
        Ok(quoted.join(" "))
    }

    /// Return the current wheel protocol, or None for local history.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot read its mouse or screen mode.
    pub fn wheel_mode(&mut self) -> Result<Option<WheelMode>> {
        wheel_mode(self.term.get())
    }

    /// Route motion only when the viewer sees a program that uses it.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot read its tracking mode.
    pub fn tracks_motion(&mut self, dragging: bool) -> Result<bool> {
        let terminal = self.term.get();
        Ok(terminal.mode(Mode::ANY_MOUSE)? || dragging && terminal.mode(Mode::BUTTON_MOUSE)?)
    }

    /// Check whether the foreground program requested pointer events.
    ///
    /// # Errors
    /// Returns an error if the terminal cannot report its mouse mode.
    pub fn mouse_tracking(&mut self) -> Result<bool> {
        Ok(self.term.get().is_mouse_tracking()?)
    }
}

pub(super) fn encode_mouse(
    terminal: &Terminal,
    action: MouseAction,
    position: (f32, f32),
    modifiers: u8,
) -> Result<Vec<u8>> {
    if !terminal.is_mouse_tracking()? {
        return Ok(Vec::new());
    }
    if !position.0.is_finite() || !position.1.is_finite() {
        return Err(Error::Pointer);
    }
    let modifiers = Modifiers::from_bits(modifiers).ok_or(Error::MouseModifiers)?;
    let button = |button| match button {
        MouseButton::Left => mouse::Button::Left,
        MouseButton::Right => mouse::Button::Right,
        MouseButton::Middle => mouse::Button::Middle,
    };
    let (action, held, count) = match action {
        MouseAction::Press(b) => (mouse::Action::Press, Some(button(b)), 1),
        MouseAction::Release(b) => (mouse::Action::Release, Some(button(b)), 1),
        MouseAction::Motion(b) => (mouse::Action::Motion, b.map(button), 1),
        MouseAction::Wheel(lines) => (
            mouse::Action::Press,
            Some(if lines < 0 {
                mouse::Button::Four
            } else {
                mouse::Button::Five
            }),
            lines.unsigned_abs().min(64) as usize,
        ),
    };
    let grid = GridSize {
        columns: terminal.cols()?,
        rows: terminal.rows()?,
    };
    let screen_width = terminal.width_px()?;
    let screen_height = terminal.height_px()?;
    let cell = CellSize::from_grid((screen_width, screen_height), grid)?;
    let cell_width = u32::from(cell.width.get());
    let cell_height = u32::from(cell.height.get());
    let mut encoder = mouse::Encoder::new()?;
    let mut event = mouse::Event::new()?;
    encoder
        .set_options_from_terminal(terminal)
        .set_any_button_pressed(held.is_some() && action != mouse::Action::Release)
        .set_size(mouse::EncoderSize {
            screen_width,
            screen_height,
            cell_width,
            cell_height,
            padding_top: 0,
            padding_bottom: 0,
            padding_left: 0,
            padding_right: 0,
        });

    event
        .set_action(action)
        .set_button(held)
        .set_mods(terminal_modifiers(modifiers))
        .set_position(mouse::Position {
            x: pixel(position.0, cell.width.get(), grid.columns),
            y: pixel(position.1, cell.height.get(), grid.rows),
        });
    let mut bytes = Vec::new();
    encoder.encode_to_vec(&event, &mut bytes)?;
    Ok(if count == 1 {
        bytes
    } else {
        bytes.repeat(count)
    })
}

/// Return one Unicode scalar value. Reject empty strings and multi-scalar text.
#[must_use]
pub fn single_char(s: &str) -> Option<char> {
    let mut it = s.chars();
    let c = it.next()?;
    it.next().is_none().then_some(c)
}

/// Send accepted input method text as UTF-8 or Kitty associated text.
/// Control characters remain separate from the associated text records.
///
/// # Errors
/// Returns an error if the terminal cannot report its keyboard flags.
pub(super) fn encode_commit(terminal: &Terminal, text: &str) -> Result<Vec<u8>> {
    use std::fmt::Write as _;

    let flags = terminal.kitty_keyboard_flags()?;
    if text.is_empty()
        || !flags.contains(key::KittyKeyFlags::REPORT_ALL | key::KittyKeyFlags::REPORT_ASSOCIATED)
    {
        return engine::input(terminal, text.as_bytes().to_vec());
    }

    let mut sequence = String::new();

    for part in text.split_inclusive(char::is_control) {
        let (text, control) = match part.chars().next_back() {
            Some(c) if c.is_control() => (&part[..part.len() - c.len_utf8()], Some(c)),
            _ => (part, None),
        };

        if !text.is_empty() {
            // A zero key code reports associated text without a physical keystroke.
            sequence.push_str("\x1b[0;1");
            let mut separator = ';';
            for c in text.chars() {
                write!(sequence, "{separator}{}", u32::from(c))
                    .expect("writing to a String is infallible");
                separator = ':';
            }
            sequence.push('u');
        }

        sequence.extend(control);
    }

    engine::input(terminal, sequence.into_bytes())
}

pub(super) fn wheel_mode(terminal: &Terminal) -> Result<Option<WheelMode>> {
    if terminal.is_mouse_tracking()? {
        Ok(Some(WheelMode::Mouse))
    } else if terminal.active_screen()? == Screen::Alternate && terminal.mode(Mode::ALT_SCROLL)? {
        Ok(Some(WheelMode::Arrows))
    } else {
        Ok(None)
    }
}

/// Encode one layout-aware key event at the PTY owner.
///
/// # Errors
/// Rejects unknown keys and invalid modifiers. Propagates terminal encoder errors.
pub(super) fn encode_key(terminal: &Terminal, input: &KeyEvent) -> Result<Vec<u8>> {
    let physical = input.key.as_str();
    let action = input.action;
    let modifiers = Modifiers::from_bits(input.modifiers).ok_or(Error::KeyModifiers)?;
    let consumed = Modifiers::from_bits(input.consumed_modifiers)
        .filter(|consumed| modifiers.contains(*consumed))
        .ok_or(Error::ConsumedModifiers)?;
    if let Some(code) = key_name::media_code(physical) {
        let flags = terminal.kitty_keyboard_flags()?;
        let report_events = flags.contains(key::KittyKeyFlags::REPORT_EVENTS);
        if flags.is_empty() || matches!(action, KeyAction::Release) && !report_events {
            return Ok(Vec::new());
        }

        let mods = modifiers.intersection(Modifiers::all()).bits() + 1;
        let bytes = match action {
            KeyAction::Repeat if report_events => format!("\x1b[{code};{mods}:2u"),
            KeyAction::Release => format!("\x1b[{code};{mods}:3u"),
            KeyAction::Press | KeyAction::Repeat if mods == 1 => format!("\x1b[{code}u"),
            KeyAction::Press | KeyAction::Repeat => format!("\x1b[{code};{mods}u"),
        };
        return Ok(bytes.into_bytes());
    }

    let mut event = key::Event::new()?;
    let key = physical_key(physical);
    if key == key::Key::Unidentified && single_char(physical).is_none() {
        return Err(Error::Key);
    }
    let action = match action {
        KeyAction::Press => key::Action::Press,
        KeyAction::Release => key::Action::Release,
        KeyAction::Repeat => key::Action::Repeat,
    };
    event
        .set_key(key)
        .set_action(action)
        .set_mods(terminal_modifiers(modifiers))
        .set_consumed_mods(terminal_modifiers(consumed))
        .set_composing(input.composing)
        .set_utf8(input.text.clone());
    if let Some(ch) = input.unshifted {
        event.set_unshifted_codepoint(ch);
    }

    let mut encoder = key::Encoder::new()?;
    encoder.set_options_from_terminal(terminal);
    if modifiers.difference(consumed).contains(Modifiers::ALT) {
        encoder.set_macos_option_as_alt(key::OptionAsAlt::True);
    }
    let mut bytes = Vec::new();
    encoder.encode_to_vec(&event, &mut bytes)?;
    if matches!(bytes.as_slice(), [0x1b, b'[', .., b'u'])
        && modifiers.difference(Modifiers::SHIFT) == Modifiers::CONTROL
        && !consumed.contains(Modifiers::CONTROL)
        && let Some(ch) = input.text.as_deref().and_then(single_char)
        && terminal.kitty_keyboard_flags()?.is_empty()
    {
        bytes.clear();
        bytes.extend(shell_control_byte(ch, modifiers));
    }
    engine::input(terminal, bytes)
}

const fn shell_control_byte(ch: char, modifiers: Modifiers) -> Option<u8> {
    match ch.to_ascii_uppercase() {
        'A'..='Z' if modifiers.contains(Modifiers::SHIFT) => None,
        c @ '@'..='_' => Some(c as u8 - b'@'),
        _ => None,
    }
}

fn terminal_modifiers(modifiers: Modifiers) -> key::Mods {
    let mut result = key::Mods::empty();
    result.set(key::Mods::SHIFT, modifiers.contains(Modifiers::SHIFT));
    result.set(key::Mods::ALT, modifiers.contains(Modifiers::ALT));
    result.set(key::Mods::CTRL, modifiers.contains(Modifiers::CONTROL));
    result.set(key::Mods::SUPER, modifiers.contains(Modifiers::PLATFORM));
    result
}

fn physical_key(k: &str) -> key::Key {
    #[cfg_attr(
        not(test),
        expect(
            clippy::enum_glob_use,
            reason = "This function maps key names to the physical key table"
        )
    )]
    use key::Key::*;

    match k {
        "enter" => Enter,
        "backspace" => Backspace,
        "tab" => Tab,
        "space" | " " => Space,
        "escape" => Escape,
        "up" => ArrowUp,
        "down" => ArrowDown,
        "left" => ArrowLeft,
        "right" => ArrowRight,
        "home" => Home,
        "end" => End,
        "pageup" => PageUp,
        "pagedown" => PageDown,
        "delete" => Delete,
        "insert" => Insert,
        name if name.starts_with('f') && name.len() > 1 => {
            const FUNCTION_KEYS: [key::Key; 24] = [
                F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18,
                F19, F20, F21, F22, F23, F24,
            ];

            key_name::function_index(name).map_or(Unidentified, |index| FUNCTION_KEYS[index])
        }
        "[" => BracketLeft,
        "]" => BracketRight,
        "\\" => Backslash,
        "-" => Minus,
        "=" => Equal,
        "/" => Slash,
        "," => Comma,
        "." => Period,
        ";" => Semicolon,
        "'" => Quote,
        "`" => Backquote,
        s => match single_char(s) {
            Some(c @ 'a'..='z') => [
                A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
            ][(c as u8 - b'a') as usize],
            Some(c @ '0'..='9') => [
                Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
            ][(c as u8 - b'0') as usize],
            _ => Unidentified,
        },
    }
}

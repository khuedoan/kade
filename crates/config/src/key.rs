//! Shortcut keys and logical terminal input.

pub mod option;

use kade_protocol::terminal::{KeyAction, KeyEvent};
use std::num::{NonZeroU32, ParseIntError};

/// A key expression that cannot produce one input event.
#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    /// The modifier is not supported.
    #[error("Unknown modifier {0:?}")]
    UnknownModifier(String),
    /// A chord specifies the same modifier twice.
    #[error("Repeated modifier {0:?}")]
    RepeatedModifier(String),
    /// Physical key codes must be positive 32-bit integers.
    #[error("Invalid physical key {0:?}")]
    Physical(String, #[source] ParseIntError),
    /// The name is neither a symbol nor a supported key.
    #[error("Unknown key {0:?}")]
    UnknownKey(String),
    /// Terminal input requires a logical key.
    #[error("Specify a logical terminal key")]
    LogicalRequired,
}

const NAMED: &[&str] = &[
    "space",
    "enter",
    "escape",
    "tab",
    "left",
    "right",
    "up",
    "down",
    "home",
    "end",
    "pageup",
    "pagedown",
    "backspace",
    "delete",
    "insert",
];

bitflags::bitflags! {
    /// Kade sends the four low bits in Kitty order. Ghostty uses a different order.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Modifiers: u8 {
        /// Select the shifted symbol.
        const SHIFT = 1;
        /// Option on macOS.
        const ALT = 2;
        /// Control on all platforms.
        const CONTROL = 4;
        /// Super or Command.
        const PLATFORM = 8;
    }
}

/// A shortcut position with its modifiers before keyboard layout translation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhysicalKey {
    code: NonZeroU32,
    modifiers: Modifiers,
}

impl PhysicalKey {
    /// Convert a desktop key position. Evdev reserves code zero.
    #[must_use]
    pub fn from_evdev(code: u32, modifiers: Modifiers) -> Option<Self> {
        NonZeroU32::new(code).map(|code| Self { code, modifiers })
    }

    /// The position used by a `physical:<code>` binding.
    #[must_use]
    pub const fn code(self) -> NonZeroU32 {
        self.code
    }

    /// The modifiers held on the physical keyboard.
    #[must_use]
    pub const fn modifiers(self) -> Modifiers {
        self.modifiers
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Key {
    Logical(String),
    Physical(NonZeroU32),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Chord {
    pub(super) modifiers: Modifiers,
    pub(super) key: Key,
}

impl Chord {
    pub(super) fn raw(chord: &str) -> Result<Self, KeyError> {
        let mut parts = chord.rsplit('+');
        let name = match parts.next().unwrap_or_default() {
            " " => "space",
            name => name.trim(),
        };

        let mut modifiers = Modifiers::default();
        for part in parts {
            let flag = match part.trim().to_ascii_lowercase().as_str() {
                "ctrl" => Modifiers::CONTROL,
                "alt" => Modifiers::ALT,
                "shift" => Modifiers::SHIFT,
                "super" | "cmd" => Modifiers::PLATFORM,
                _ => return Err(KeyError::UnknownModifier(part.to_owned())),
            };
            if modifiers.contains(flag) {
                return Err(KeyError::RepeatedModifier(part.to_owned()));
            }
            modifiers.insert(flag);
        }

        let name = name.to_ascii_lowercase();
        let key = if let Some(code) = name.strip_prefix("physical:") {
            let code = code
                .parse::<NonZeroU32>()
                .map_err(|source| KeyError::Physical(name, source))?;
            Key::Physical(code)
        } else {
            if !(name.chars().count() == 1 && !name.chars().any(char::is_whitespace)
                || NAMED.contains(&name.as_str())
                || media_code(&name).is_some()
                || function_index(&name).is_some())
            {
                return Err(KeyError::UnknownKey(name));
            }
            Key::Logical(name)
        };

        Ok(Self { modifiers, key })
    }
}

/// Translate a single logical chord to a terminal key event.
///
/// # Errors
/// Rejects physical key codes, unknown keys and duplicate or unknown modifiers.
pub fn input(chord: &str, action: KeyAction) -> Result<KeyEvent, KeyError> {
    let Chord { modifiers, key } = Chord::raw(chord)?;
    let Key::Logical(key) = key else {
        return Err(KeyError::LogicalRequired);
    };

    let mut event = event(&key, modifiers, action, None);
    if modifiers.contains(Modifiers::SHIFT) {
        const PLAIN: &str = r"`1234567890-=[]\;',./";
        const SHIFTED: &str = r#"~!@#$%^&*()_+{}|:"<>?"#;
        if let Some(index) = event.unshifted.and_then(|c| PLAIN.find(c)) {
            event.text = Some(SHIFTED[index..=index].to_owned());
        }
    }
    Ok(event)
}

/// Build a key event before applying the host's terminal modes.
#[must_use]
pub fn event(key: &str, modifiers: Modifiers, action: KeyAction, text: Option<String>) -> KeyEvent {
    let unshifted = match key {
        "space" => Some(' '),
        _ if key.chars().count() == 1 => key.chars().next(),
        _ => None,
    };
    let text = text.or_else(|| {
        unshifted.map(|ch| {
            if modifiers.contains(Modifiers::SHIFT) {
                ch.to_uppercase().collect()
            } else {
                ch.to_string()
            }
        })
    });
    KeyEvent {
        key: key.to_owned(),
        modifiers: modifiers.bits(),
        action,
        consumed_modifiers: 0,
        composing: false,
        unshifted,
        text,
    }
}

/// Return the zero-based position of F1 through F24.
#[must_use]
pub fn function_index(name: &str) -> Option<usize> {
    let digits = name.strip_prefix('f')?;
    if !digits.as_bytes().first()?.is_ascii_digit() || digits.starts_with('0') {
        return None;
    }

    let number = digits.parse::<usize>().ok()?;
    (1..=24).contains(&number).then(|| number - 1)
}

/// Kitty keyboard protocol number for a media key.
#[must_use]
pub fn media_code(key: &str) -> Option<u32> {
    Some(match key {
        "media_play" => 57428,
        "media_pause" => 57429,
        "media_play_pause" => 57430,
        "media_stop" => 57432,
        "media_fast_forward" => 57433,
        "media_rewind" => 57434,
        "media_next" => 57435,
        "media_previous" => 57436,
        "media_record" => 57437,
        "volume_down" => 57438,
        "volume_up" => 57439,
        "volume_mute" => 57440,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positive_physical_codes_are_only_valid_in_bindings() {
        for key in ["physical:0", "physical:-1", "physical:4294967296"] {
            assert!(matches!(Chord::raw(key), Err(KeyError::Physical(..))));
        }
        assert!(matches!(
            Chord::raw("physical:4294967295").unwrap().key,
            Key::Physical(NonZeroU32::MAX)
        ));
        assert!(matches!(
            input("physical:1", KeyAction::Press),
            Err(KeyError::LogicalRequired)
        ));
        assert!(matches!(
            Chord::raw("cmd+super+c"),
            Err(KeyError::RepeatedModifier(_))
        ));
    }

    #[test]
    fn keyboard_names_and_modifiers_have_one_wire_encoding() -> Result<(), KeyError> {
        let key = input("Ctrl+alt+Shift+Super+F24", KeyAction::Press)?;
        assert_eq!(key.key, "f24");
        assert_eq!(key.modifiers, 15);
        assert_eq!(input("ctrl+c", KeyAction::Press)?.modifiers, 4);
        assert_eq!(input(" ", KeyAction::Press)?.key, "space");
        assert_eq!(input("ctrl+ ", KeyAction::Press)?.modifiers, 4);

        for name in [
            "ctrl+ctrl+c",
            "cmd+super+c",
            "physical:23",
            "f0",
            "f01",
            "f25",
            "f+1",
            "unknown",
        ] {
            assert!(input(name, KeyAction::Press).is_err(), "{name}");
        }

        Ok(())
    }
}

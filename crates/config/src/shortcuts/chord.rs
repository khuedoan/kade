//! Normalize binding names and keyboard events before matching a shortcut.

use crate::key::{Chord, Key, KeyError, Modifiers};

impl Chord {
    pub(super) fn parse(chord: &str) -> Result<Self, KeyError> {
        let mut chord = Self::raw(chord)?;
        if let Key::Logical(name) = &mut chord.key {
            let (base, modifiers) = chord.modifiers.normalize_key(name);
            chord.modifiers = modifiers;
            if base != name {
                *name = base.to_owned();
            }
        }
        Ok(chord)
    }
}

impl Modifiers {
    pub(super) const fn text_only(self) -> bool {
        self.difference(Self::SHIFT).is_empty()
    }

    /// A platform can report the shifted symbol instead of the base key.
    pub(super) fn normalize_key(self, key: &str) -> (&str, Self) {
        let base = match key {
            ":" => ";",
            "?" => "/",
            "{" if self.intersects(Self::PLATFORM | Self::ALT) => "[",
            "}" if self.intersects(Self::PLATFORM | Self::ALT) => "]",
            _ => return (key, self),
        };
        (base, self | Self::SHIFT)
    }
}

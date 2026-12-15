//! Hardware Option key behavior for Apple terminal clients.

use serde::{Deserialize, Serialize};

/// The user's preference for the hardware Option key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionKeyBehavior {
    /// Send Alt with U.S. input sources. Use layout text elsewhere.
    #[default]
    Automatic,
    /// Send Alt chords.
    Alt,
    /// Use the text from the input source.
    Text,
    /// Send Alt with the left Option key.
    LeftAlt,
    /// Send Alt with the right Option key.
    RightAlt,
}

/// The Option sides reported for a chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionKeySides {
    /// The platform did not report a side.
    Unknown,
    /// The left Option key is down.
    Left,
    /// The right Option key is down.
    Right,
    /// Both Option keys are down.
    Both,
}

/// The layout information available to the Option key policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppleKeyboardLayout {
    /// A U.S. input source.
    Us,
    /// A different or unknown input source.
    Other,
}

impl AppleKeyboardLayout {
    /// Classify a macOS input source ID.
    #[must_use]
    pub fn from_input_source(source: &str) -> Self {
        match source {
            "com.apple.keylayout.US"
            | "com.apple.keylayout.ABC"
            | "com.apple.keylayout.USInternational-PC" => Self::Us,
            _ => Self::Other,
        }
    }
}

/// The Option key behavior for the current input source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionKeyMode {
    /// Send an Alt chord.
    Alt,
    /// Use the input source's text.
    Text,
}

/// The disposition of a printable key position pressed with Option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionKeyInput {
    /// Send the base key with Alt.
    Alt,
    /// Send the available layout text.
    Text,
    /// Leave the key with the input method until it produces text.
    InputMethod,
}

impl OptionKeyBehavior {
    /// Apply the preference to the active input source and Option sides.
    /// Use Automatic when a side-specific preference has no side information.
    #[must_use]
    pub const fn resolve(
        self,
        layout: AppleKeyboardLayout,
        sides: OptionKeySides,
    ) -> OptionKeyMode {
        match (self, sides) {
            (Self::Alt, _)
            | (Self::LeftAlt, OptionKeySides::Left | OptionKeySides::Both)
            | (Self::RightAlt, OptionKeySides::Right | OptionKeySides::Both) => OptionKeyMode::Alt,
            (Self::Text, _)
            | (Self::LeftAlt, OptionKeySides::Right)
            | (Self::RightAlt, OptionKeySides::Left) => OptionKeyMode::Text,
            (Self::Automatic, _) | (Self::LeftAlt | Self::RightAlt, OptionKeySides::Unknown) => {
                match layout {
                    AppleKeyboardLayout::Us => OptionKeyMode::Alt,
                    AppleKeyboardLayout::Other => OptionKeyMode::Text,
                }
            }
        }
    }
}

impl OptionKeyMode {
    /// Decide what to do with text from an Option chord.
    #[must_use]
    pub fn input(self, text: &str) -> OptionKeyInput {
        match self {
            Self::Text if text.is_empty() => OptionKeyInput::InputMethod,
            Self::Text if text.chars().all(|c| !c.is_control()) => OptionKeyInput::Text,
            Self::Alt | Self::Text => OptionKeyInput::Alt,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AppleKeyboardLayout, OptionKeyBehavior, OptionKeyInput, OptionKeySides};

    #[test]
    fn option_policy_selects_alt_text_or_composition() {
        use OptionKeyBehavior::{Alt, Automatic, Text};

        for (behavior, source, text, expected) in [
            (
                Automatic,
                "com.apple.keylayout.US",
                "∫",
                OptionKeyInput::Alt,
            ),
            (
                Automatic,
                "com.apple.keylayout.ABC",
                "∫",
                OptionKeyInput::Alt,
            ),
            (
                Automatic,
                "com.apple.keylayout.USInternational-PC",
                "∫",
                OptionKeyInput::Alt,
            ),
            (
                Automatic,
                "com.apple.keylayout.German",
                "[",
                OptionKeyInput::Text,
            ),
            (Automatic, "", "", OptionKeyInput::InputMethod),
            (Alt, "com.apple.keylayout.German", "[", OptionKeyInput::Alt),
            (Alt, "com.apple.keylayout.German", "", OptionKeyInput::Alt),
            (Text, "com.apple.keylayout.US", "∫", OptionKeyInput::Text),
        ] {
            let layout = AppleKeyboardLayout::from_input_source(source);
            assert_eq!(
                behavior
                    .resolve(layout, OptionKeySides::Unknown)
                    .input(text),
                expected
            );
        }
    }
}

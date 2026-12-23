use crate::actions::Command;
use crate::platform::keyboard::{key_modifiers, physical_key};
#[cfg(test)]
use anyhow::Result;
use gpui::prelude::*;
use gpui::{Context, Div, KeyDownEvent, Keystroke, div, px, rgb};
#[cfg(test)]
use kade_config::commands::Builtin;
use kade_config::commands::{Invocation, binding_label};
use kade_config::shortcuts::{self, Engine, SEQUENCE_TIMEOUT};
#[cfg(test)]
use kade_protocol::api::window::SplitDirection;

pub(crate) type Shortcuts = Engine<Command>;
pub(crate) type KeyMatch = shortcuts::KeyMatch<Command>;

pub(crate) fn default_command(key: &Keystroke) -> Option<Command> {
    if key.modifiers.function {
        return None;
    }
    Invocation::shortcut(&key.key, key_modifiers(key.modifiers)).map(Command::from)
}

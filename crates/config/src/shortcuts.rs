//! Resolve layered shortcuts, key sequences and command hints.

mod chord;
mod defaults;

use crate::commands::{Builtin, Invocation, ModeCommand};
use crate::key::{Chord, Key, KeyError, Modifiers, PhysicalKey};
use crate::lua::bindings::{Bindings, Shortcuts as ShortcutConfig};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A chord, mode or action that prevents shortcut resolution.
#[derive(Debug, thiserror::Error)]
pub enum ShortcutError {
    /// A binding enters a mode that does not exist.
    #[error("Unknown shortcut mode {0:?}")]
    UnknownMode(String),
    /// A binding refers to an unavailable command.
    #[error("Unknown command {0:?}")]
    UnknownCommand(String),
    /// One key expression in a sequence is invalid.
    #[error("Invalid shortcut {0:?}")]
    Chord(String, #[source] KeyError),
    /// A mode name violates the length or character limit.
    #[error("Invalid shortcut mode name {0:?}")]
    ModeName(String),
    /// A mode contains an invalid binding.
    #[error("Invalid bindings for shortcut mode {0:?}")]
    Bindings(String, #[source] Box<Self>),
    /// Only individual chords can be disabled.
    #[error("Use false with a single chord")]
    Unbind,
    /// Two bindings match the same prefix.
    #[error("Shortcut {0:?} conflicts with another shortcut")]
    Conflict(String),
    /// The recorder found an existing global binding.
    #[error("{key} is already assigned to {owner}")]
    Assigned {
        /// The attempted shortcut.
        key: String,
        /// The existing action or key sequence.
        owner: String,
    },
}

/// Format a default key label in the syntax accepted by Lua configuration.
#[must_use]
pub fn key_name(label: &str) -> String {
    label
        .replace('↑', "up")
        .replace('↓', "down")
        .replace(' ', "+")
        .to_ascii_lowercase()
}

/// Time available after each chord of an unfinished sequence.
pub const SEQUENCE_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Clone)]
enum Action<T> {
    Unbind,
    Run(T),
    EnterMode(usize),
    ExitMode,
    ExitAllModes,
}

impl<T> Action<T> {
    fn resolve(
        name: &str,
        modes: &[String],
        command: &impl Fn(&str) -> Option<T>,
    ) -> Result<Self, ShortcutError> {
        match ModeCommand::parse(name) {
            Some(ModeCommand::Enter(mode)) => {
                let index = modes
                    .iter()
                    .position(|item| item == mode)
                    .ok_or_else(|| ShortcutError::UnknownMode(mode.to_owned()))?;
                Ok(Self::EnterMode(index))
            }
            Some(ModeCommand::Exit) => Ok(Self::ExitMode),
            Some(ModeCommand::ExitAll) => Ok(Self::ExitAllModes),
            None => command(name)
                .map(Self::Run)
                .ok_or_else(|| ShortcutError::UnknownCommand(name.to_owned())),
        }
    }
}

#[derive(Clone)]
struct Binding<T> {
    keys: Arc<[Chord]>,
    action: Action<T>,
    name: Option<String>,
    label: String,
}

/// A named layer of bindings. The most recent layer has priority.
#[derive(Clone)]
pub struct Mode<T> {
    /// Identifier used by `Enter shortcut mode`.
    pub name: String,
    bindings: Vec<Binding<T>>,
    /// Remove this layer after it runs a command or enters another mode.
    pub once: bool,
    /// Consume keys that have no binding in this layer.
    pub exclusive: bool,
}

impl<T> Mode<T> {
    /// List labels and actions in this mode. Disabled keys have no action.
    pub fn bindings(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.bindings.iter().map(Binding::description)
    }
}

#[derive(Clone, Copy)]
struct KeyPress<'event> {
    key: &'event str,
    modifiers: Modifiers,
    physical: Option<PhysicalKey>,
}

impl KeyPress<'_> {
    fn matches(self, chord: &Chord) -> bool {
        match &chord.key {
            Key::Logical(key) => {
                self.modifiers == chord.modifiers && key.eq_ignore_ascii_case(self.key)
            }
            Key::Physical(code) => self
                .physical
                .is_some_and(|key| key.code() == *code && key.modifiers() == chord.modifiers),
        }
    }

    fn select<'bindings, T>(
        self,
        bindings: &'bindings [Binding<T>],
        prefix: &[Chord],
        in_palette: bool,
    ) -> Option<&'bindings Binding<T>> {
        let mut primary = None;
        let mut fallback = None;

        for binding in bindings {
            let Some(chord) = binding.next(prefix).filter(|chord| self.matches(chord)) else {
                continue;
            };

            let preferred = self.physical.is_none() || matches!(chord.key, Key::Physical(_));

            if in_palette && !binding.opens_palette() {
                let slot = if preferred {
                    &mut primary
                } else {
                    &mut fallback
                };
                slot.get_or_insert(binding);
            } else if preferred {
                return Some(binding);
            } else {
                fallback = Some(binding);
            }
        }

        primary.or(fallback)
    }
}

impl<T> Binding<T> {
    fn parse_keys(label: &str) -> Result<Arc<[Chord]>, ShortcutError> {
        label
            .split('>')
            .map(Chord::parse)
            .collect::<Result<_, _>>()
            .map_err(|source| ShortcutError::Chord(label.to_owned(), source))
    }

    fn conflicts(&self, keys: &[Chord]) -> bool {
        self.keys.starts_with(keys) || keys.starts_with(&self.keys)
    }

    fn next(&self, prefix: &[Chord]) -> Option<&Chord> {
        self.keys.strip_prefix(prefix)?.first()
    }

    fn opens_palette(&self) -> bool {
        self.name.as_deref() == Some(Builtin::OpenCommandPalette.invocation())
    }

    fn description(&self) -> (&str, Option<&str>) {
        (&self.label, self.name.as_deref())
    }
}

#[derive(Clone)]
struct Pending {
    keys: Arc<[Chord]>,
    matched: usize,
    deadline: Instant,
}

/// Validated bindings and the current sequence and mode stack for one window.
#[derive(Clone)]
pub struct Engine<T> {
    show_hints: bool,
    user_bindings: usize,
    reassigned: Vec<Builtin>,
    bindings: Vec<Binding<T>>,
    modes: Vec<Mode<T>>,

    active_modes: Vec<usize>,
    pending: Option<Pending>,
}

/// How the caller should handle this key press.
pub enum KeyMatch<T> {
    /// Try the built-in shortcut.
    Default,
    /// Bypass the built-in shortcut and pass the key to the focused input.
    Unbound,
    /// Consume the key without running a command.
    Pending,
    /// Run the command bound to the completed sequence.
    Run(T),
}

impl<T> Default for Engine<T> {
    fn default() -> Self {
        Self {
            show_hints: true,
            user_bindings: 0,
            reassigned: Vec::new(),
            bindings: Vec::new(),
            modes: Vec::new(),

            active_modes: Vec::new(),
            pending: None,
        }
    }
}

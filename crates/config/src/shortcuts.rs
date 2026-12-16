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

impl<T: Clone> Engine<T> {
    pub(super) fn try_new(
        config: ShortcutConfig,
        resolve: impl Fn(&str) -> Option<T>,
    ) -> Result<Self, ShortcutError> {
        let ShortcutConfig {
            show_hints,
            bindings: overrides,
            modes,
        } = config;
        let names: Vec<_> = modes.keys().cloned().collect();
        let bindings = Self::parse_bindings(overrides, &names, &resolve)?;

        let modes = modes
            .into_iter()
            .map(|(name, options)| {
                if name.is_empty()
                    || name.len() > 32
                    || name
                        .bytes()
                        .any(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
                {
                    return Err(ShortcutError::ModeName(name));
                }

                let bindings = Self::parse_bindings(options.bindings, &names, &resolve)
                    .map_err(|source| ShortcutError::Bindings(name.clone(), Box::new(source)))?;

                Ok(Mode {
                    name,
                    bindings,
                    once: options.once,
                    exclusive: options.exclusive.unwrap_or(true),
                })
            })
            .collect::<Result<_, ShortcutError>>()?;

        Ok(Self {
            show_hints: show_hints.unwrap_or(true),
            user_bindings: bindings.len(),
            bindings,
            modes,
            ..Self::default()
        })
    }

    fn parse_bindings(
        overrides: Bindings,
        modes: &[String],
        resolve: &impl Fn(&str) -> Option<T>,
    ) -> Result<Vec<Binding<T>>, ShortcutError> {
        let mut bindings: Vec<Binding<T>> = Vec::new();
        for (label, name) in overrides {
            let keys = Binding::<T>::parse_keys(&label)?;
            let action = if let Some(name) = name.as_deref() {
                Action::resolve(name, modes, resolve)?
            } else {
                if keys.len() != 1 {
                    return Err(ShortcutError::Unbind);
                }
                Action::Unbind
            };

            if bindings.iter().any(|binding| binding.conflicts(&keys)) {
                return Err(ShortcutError::Conflict(label));
            }

            bindings.push(Binding {
                keys,
                action,
                name,
                label,
            });
        }

        Ok(bindings)
    }

    fn add_default(
        &mut self,
        label: String,
        name: String,
        action: Action<T>,
    ) -> Result<(), ShortcutError> {
        let keys = Binding::<T>::parse_keys(&label)?;
        if !self.bindings.iter().any(|binding| binding.conflicts(&keys)) {
            self.bindings.push(Binding {
                keys,
                action,
                name: Some(name),
                label,
            });
        }
        Ok(())
    }

    /// Prefer a user binding, then the first default key that is still available.
    #[must_use]
    pub fn hint(&self, name: &str) -> &str {
        self.bindings[..self.user_bindings]
            .iter()
            .find(|binding| binding.name.as_deref() == Some(name))
            .map(|binding| binding.label.as_str())
            .or_else(|| {
                Builtin::parse(name)?
                    .keys()
                    .iter()
                    .copied()
                    .find(|key| !self.shadows(key))
            })
            .or_else(|| {
                self.bindings[self.user_bindings..]
                    .iter()
                    .find(|binding| binding.name.as_deref() == Some(name))
                    .map(|binding| binding.label.as_str())
            })
            .unwrap_or_default()
    }

    /// Check whether an override uses the first chord of a default shortcut.
    #[must_use]
    pub fn shadows(&self, default: &str) -> bool {
        if self.bindings.is_empty() || default.is_empty() {
            return false;
        }

        Chord::parse(&key_name(default)).is_ok_and(|chord| {
            self.bindings
                .iter()
                .any(|binding| binding.keys.first() == Some(&chord))
        })
    }

    /// Can this position start or continue a shortcut in the global or active layers?
    /// Window shortcuts keep priority for other positions.
    #[must_use]
    pub fn binds_position(&self, position: PhysicalKey) -> bool {
        let chord = Chord {
            modifiers: position.modifiers(),
            key: Key::Physical(position.code()),
        };
        let layers = self
            .active_modes
            .iter()
            .flat_map(|&index| &self.modes[index].bindings);
        let prefix = self
            .deadline()
            .filter(|&until| until > Instant::now())
            .map(|_| self.prefix());
        self.bindings.iter().chain(layers).any(|binding| {
            binding.keys.first() == Some(&chord)
                || prefix.is_some_and(|prefix| binding.next(prefix) == Some(&chord))
        })
    }

    /// List global labels and actions, including disabled shortcuts.
    pub fn bindings(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.bindings.iter().map(Binding::description)
    }

    /// All configured layers, in the order used by [`Self::mode`].
    #[must_use]
    pub fn modes(&self) -> &[Mode<T>] {
        &self.modes
    }

    /// Whether to display possible continuations.
    #[must_use]
    pub const fn show_hints(&self) -> bool {
        self.show_hints
    }

    /// Whether the user left the global bindings unchanged.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    fn active_bindings(
        &self,
        in_palette: bool,
        next: Option<KeyPress<'_>>,
    ) -> (Option<usize>, &[Binding<T>]) {
        if !in_palette {
            for (layer, &index) in self.active_modes.iter().enumerate().rev() {
                let mode = &self.modes[index];
                if mode.exclusive
                    || mode.bindings.iter().any(|binding| {
                        binding
                            .next(self.prefix())
                            .is_some_and(|chord| next.is_none_or(|press| press.matches(chord)))
                    })
                {
                    return (Some(layer), &mode.bindings);
                }
            }
        }

        (None, &self.bindings)
    }

    /// List the enabled continuations visible in the current input context.
    pub fn next_keys(&self, in_palette: bool) -> impl Iterator<Item = (&str, &str)> {
        let bindings =
            if self.show_hints && (self.waiting() || !in_palette && self.mode().is_some()) {
                self.active_bindings(in_palette, None).1
            } else {
                &[]
            };

        bindings.iter().filter_map(move |binding| {
            let name = binding.name.as_deref()?;
            if binding.next(self.prefix()).is_none() || in_palette && !binding.opens_palette() {
                return None;
            }

            let mut keys = binding.label.as_str();
            for _ in self.prefix() {
                keys = keys.split_once('>')?.1;
            }

            Some((keys.trim(), name))
        })
    }

    fn prefix(&self) -> &[Chord] {
        self.pending
            .as_ref()
            .map_or(&[], |pending| &pending.keys[..pending.matched])
    }

    /// When to cancel the pending sequence, if any.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|pending| pending.deadline)
    }

    /// Whether a sequence needs another chord.
    #[must_use]
    pub const fn waiting(&self) -> bool {
        self.pending.is_some()
    }

    /// Index of the most recent active layer.
    #[must_use]
    pub fn mode(&self) -> Option<usize> {
        self.active_modes.last().copied()
    }

    /// Label of the current layer for the status bar.
    #[must_use]
    pub fn mode_name(&self) -> Option<&str> {
        self.mode().map(|mode| self.modes[mode].name.as_str())
    }

    fn finish(&mut self, layer: Option<usize>, action: Action<T>) -> KeyMatch<T> {
        self.clear();
        if let Some(index) = layer
            && self.modes[self.active_modes[index]].once
            && matches!(action, Action::Run(_) | Action::EnterMode(_))
        {
            self.active_modes.remove(index);
        }

        match action {
            Action::Run(command) => return KeyMatch::Run(command),
            Action::EnterMode(mode) => {
                if let Some(previous) = self.active_modes.iter().position(|&index| index == mode) {
                    self.active_modes.truncate(previous);
                }
                self.active_modes.push(mode);
            }
            Action::ExitMode => {
                self.active_modes.pop();
            }
            Action::ExitAllModes => self.active_modes.clear(),
            Action::Unbind if layer.is_none() => return KeyMatch::Unbound,
            Action::Unbind => {}
        }

        KeyMatch::Pending
    }

    /// Cancel the pending sequence and leave all modes in place.
    pub fn clear(&mut self) {
        self.pending = None;
    }

    /// Resolve a logical key when the event has no physical key code.
    pub fn key(&mut self, key: &str, modifiers: Modifiers, in_palette: bool) -> KeyMatch<T> {
        self.key_with_physical(key, modifiers, None, in_palette)
    }

    /// Resolve the top matching layer, preferring physical keys within that layer.
    /// In the palette, reserve unmodified text for the search field.
    pub fn key_with_physical(
        &mut self,
        key: &str,
        modifiers: Modifiers,
        physical: Option<PhysicalKey>,
        in_palette: bool,
    ) -> KeyMatch<T> {
        let mode = self.mode().filter(|_| !in_palette);
        if self.bindings.is_empty() && mode.is_none() {
            return self.direct_match(key, modifiers);
        }

        let (key, modifiers) = modifiers.normalize_key(key);
        let press = KeyPress {
            key,
            modifiers,
            physical,
        };

        let now = Instant::now();
        if self.deadline().is_some_and(|deadline| now >= deadline) {
            self.clear();
        }

        if key.eq_ignore_ascii_case("escape") {
            if self.waiting() {
                self.clear();
                return KeyMatch::Pending;
            }

            if let Some(index) = mode
                && !self.modes[index]
                    .bindings
                    .iter()
                    .any(|binding| binding.next(&[]).is_some_and(|chord| press.matches(chord)))
            {
                return self.finish(None, Action::ExitMode);
            }
        }

        let mut selected = self.select(press, in_palette);
        if selected.1.is_none() && self.waiting() {
            self.clear();
            selected = self.select(press, in_palette);
        }
        let (layer, Some(binding)) = selected else {
            return if selected.0.is_some() {
                KeyMatch::Pending
            } else {
                self.direct_match(key, modifiers)
            };
        };
        if in_palette && !binding.opens_palette() {
            self.clear();
            return KeyMatch::Unbound;
        }

        let matched = self.prefix().len() + 1;
        if matched == binding.keys.len() {
            return self.finish(layer, binding.action.clone());
        }

        debug_assert!(
            matched < binding.keys.len(),
            "Only unfinished sequences can wait"
        );
        self.pending = Some(Pending {
            keys: Arc::clone(&binding.keys),
            matched,
            deadline: now + SEQUENCE_TIMEOUT,
        });
        KeyMatch::Pending
    }

    fn direct_match(&self, key: &str, modifiers: Modifiers) -> KeyMatch<T> {
        if !self.reassigned.is_empty()
            && let Some(Invocation::Builtin(action)) = Invocation::shortcut(key, modifiers)
            && self.reassigned.contains(&action)
        {
            return KeyMatch::Unbound;
        }

        KeyMatch::Default
    }

    fn select(
        &self,
        press: KeyPress<'_>,
        in_palette: bool,
    ) -> (Option<usize>, Option<&Binding<T>>) {
        if in_palette && !self.waiting() && press.modifiers.text_only() {
            return (None, None);
        }
        let (layer, bindings) = self.active_bindings(in_palette, Some(press));
        (layer, press.select(bindings, self.prefix(), in_palette))
    }
}

#[cfg(test)]
mod tests;

use super::{Action, Binding, Engine, Mode, ShortcutError, key_name};
use crate::commands::{Builtin, Invocation, SplitStep};
use crate::key::{Chord, Key, Modifiers};
use kade_protocol::api::window::SplitDirection;
use std::collections::BTreeMap;
use std::sync::LazyLock;

const MODIFIER: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "alt"
};

fn defaults() -> impl Iterator<Item = (String, Invocation)> {
    let builtins = Builtin::ALL.iter().flat_map(|&action| {
        action
            .keys()
            .iter()
            .map(move |key| (key_name(key), Invocation::Builtin(action)))
    });
    let positions = (1..=9).map(|number| {
        (
            format!("{MODIFIER}+{number}"),
            Invocation::WindowAt(number - 1),
        )
    });
    builtins.chain(positions)
}

impl Invocation {
    /// Use the same modifier and key parser for default and user bindings.
    pub fn shortcut(key: &str, modifiers: Modifiers) -> Option<Self> {
        static KEYS: LazyLock<Vec<(Chord, Invocation)>> = LazyLock::new(|| {
            defaults()
                .map(|(name, command)| {
                    (
                        Chord::parse(&name).expect("valid built-in shortcut"),
                        command,
                    )
                })
                .collect()
        });

        if modifiers.text_only() {
            return None;
        }

        let (key, modifiers) = modifiers.normalize_key(key);
        KEYS.iter().find_map(|(chord, action)| {
            let Key::Logical(name) = &chord.key else {
                return None;
            };

            let same_key =
                name == key || key == "+" && *action == Self::Builtin(Builtin::IncreaseFontSize);
            (same_key && chord.modifiers == modifiers).then_some(*action)
        })
    }
}

impl<T: Clone> Engine<T> {
    /// Include defaults, user shortcuts and explicit unbindings.
    #[must_use]
    pub fn effective_bindings(&self) -> BTreeMap<String, Option<String>> {
        let defaults = defaults()
            .filter(|(key, action)| !self.shadows(key) && !self.is_reassigned(*action))
            .map(|(key, command)| (key, Some(command.to_string())));
        defaults
            .chain(
                self.bindings()
                    .map(|(key, action)| (key.to_owned(), action.map(str::to_owned))),
            )
            .collect()
    }

    fn is_reassigned(&self, action: Invocation) -> bool {
        matches!(action, Invocation::Builtin(action) if self.reassigned.contains(&action))
    }

    /// Replace global bindings for the selected commands. Mode bindings keep their scope.
    ///
    /// # Errors
    /// Rejects invalid chords and conflicts with other global bindings or defaults.
    /// Rebuild overrides from an engine with its defaults installed.
    pub fn with_global_shortcuts(
        mut self,
        overrides: Vec<(Builtin, String)>,
        resolve: impl Fn(Builtin) -> T,
    ) -> Result<Self, ShortcutError> {
        if overrides.is_empty() {
            return Ok(self);
        }

        let targets: Vec<_> = overrides.iter().map(|(action, _)| *action).collect();
        let mut user_count = 0;
        let mut index = 0;
        self.bindings.retain(|binding| {
            let keep = !binding
                .name
                .as_deref()
                .and_then(Builtin::parse)
                .is_some_and(|action| targets.contains(&action));
            if keep && index < self.user_bindings {
                user_count += 1;
            }
            index += 1;
            keep
        });
        self.user_bindings = user_count;
        self.reassigned = targets;
        self.clear();

        for (action, label) in overrides {
            let keys = Binding::<T>::parse_keys(&label)?;
            let owner = self
                .bindings
                .iter()
                .find(|binding| binding.conflicts(&keys))
                .map(|binding| {
                    binding.name.as_deref().map_or_else(
                        || format!("disabled shortcut {}", binding.label),
                        |name| {
                            Builtin::parse(name)
                                .map_or_else(|| name.to_owned(), |action| action.label().to_owned())
                        },
                    )
                })
                .or_else(|| {
                    defaults()
                        .filter(|(_, other)| !self.is_reassigned(*other))
                        .find(|(name, _)| {
                            !self.shadows(name)
                                && Chord::parse(name)
                                    .is_ok_and(|chord| keys.first() == Some(&chord))
                        })
                        .map(|(_, other)| match other {
                            Invocation::Builtin(builtin) => builtin.label().to_owned(),
                            other => other.to_string(),
                        })
                });
            if let Some(owner) = owner {
                return Err(ShortcutError::Assigned { key: label, owner });
            }

            self.bindings.insert(
                self.user_bindings,
                Binding {
                    keys,
                    action: Action::Run(resolve(action)),
                    name: Some(action.invocation().into()),
                    label,
                },
            );
            self.user_bindings += 1;
        }

        Ok(self)
    }

    /// Add the built-in sequences and modes unless a user binding replaces them.
    ///
    /// # Errors
    /// Returns an error if a default contains an invalid chord.
    pub fn install_defaults(
        &mut self,
        resolve: impl Fn(Invocation) -> T,
    ) -> Result<(), ShortcutError> {
        let leader = |suffix: &str| format!("{MODIFIER}+;>{suffix}");
        for (suffix, action) in [
            ("a", Builtin::Activity),
            ("m", Builtin::MovePaneToTab),
            ("shift+;", Builtin::OpenCommandPalette),
            ("shift+/", Builtin::GettingStarted),
            ("w>f", Builtin::FullScreen),
            ("tab>tab", Builtin::LastTab),
            ("s>c", Builtin::OpenConfig),
            ("s>r", Builtin::ReloadConfig),
            ("w>s", Builtin::Split(SplitDirection::Down)),
            ("w>v", Builtin::Split(SplitDirection::Right)),
            ("w>=", Builtin::BalanceSplits),
            ("tab>n", Builtin::NewTab),
            ("tab>[", Builtin::MoveTabEarlier),
            ("tab>]", Builtin::MoveTabLater),
            ("o>t", Builtin::OpenTabWindow),
            ("o>f", Builtin::PreviewFile),
            ("t>f", Builtin::FloatOrDockPane),
            ("t>b", Builtin::ToggleSidebar),
            ("p>p", Builtin::SwitchSession),
            ("p>w", Builtin::PickWorktree),
            ("p>a", Builtin::ProjectAgents),
            ("p>n", Builtin::NewSession),
        ] {
            self.bind_default(leader(suffix), Invocation::Builtin(action), &resolve)?;
        }
        self.bind_default_mode(
            &resolve,
            leader("w>r"),
            "resize",
            &[
                ("h", Builtin::Resize(SplitStep::Shrink)),
                ("l", Builtin::Resize(SplitStep::Grow)),
                ("-", Builtin::Resize(SplitStep::Shrink)),
                ("=", Builtin::Resize(SplitStep::Grow)),
            ],
        )?;
        for digit in 1..=9 {
            self.bind_default(
                leader(&digit.to_string()),
                Invocation::MoveToWindowAt(digit - 1),
                &resolve,
            )?;
        }
        Ok(())
    }

    fn bind_default(
        &mut self,
        label: String,
        command: Invocation,
        resolve: &impl Fn(Invocation) -> T,
    ) -> Result<(), ShortcutError> {
        self.add_default(label, command.to_string(), Action::Run(resolve(command)))
    }

    fn bind_default_mode(
        &mut self,
        resolve: &impl Fn(Invocation) -> T,
        label: String,
        name: &str,
        actions: &[(&str, Builtin)],
    ) -> Result<(), ShortcutError> {
        let index = self
            .modes
            .iter()
            .position(|mode| mode.name == name)
            .unwrap_or(self.modes.len());
        let count = self.bindings.len();
        self.add_default(
            label,
            format!("mode.enter {name}"),
            Action::EnterMode(index),
        )?;
        if count != self.bindings.len() && index == self.modes.len() {
            let mut layer = Self::default();
            for &(key, command) in actions {
                layer.bind_default(key.into(), Invocation::Builtin(command), resolve)?;
            }
            self.modes.push(Mode {
                name: name.into(),
                bindings: layer.bindings,
                once: false,
                exclusive: true,
            });
        }
        Ok(())
    }
}

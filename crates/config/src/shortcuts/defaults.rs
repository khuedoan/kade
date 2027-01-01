use super::{Action, Engine, Mode, ShortcutError, key_name};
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
            .filter(|(key, _)| !self.shadows(key))
            .map(|(key, command)| (key, Some(command.to_string())));
        defaults
            .chain(
                self.bindings()
                    .map(|(key, action)| (key.to_owned(), action.map(str::to_owned))),
            )
            .collect()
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

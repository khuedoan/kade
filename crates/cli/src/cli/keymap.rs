//! Inspect the same action catalog and shortcut layers as the desktop.

use anyhow::{Context as _, Result};
use kade_config::Config;
use kade_config::commands::{Builtin, Invocation, Origin};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

pub(super) fn actions() -> Result<()> {
    let presets = Builtin::ALL.iter().map(|action| {
        (
            action.invocation(),
            action.label(),
            action.allows(Origin::Client),
        )
    });
    let actions: BTreeMap<_, _> = presets
        .chain(Invocation::forms())
        .map(|(invocation, label, client)| {
            let id = invocation.split_once(' ').map_or(invocation, |(id, _)| id);
            (invocation, json!({"id":id, "label":label, "client":client}))
        })
        .collect();
    println!("{}", serde_json::to_string_pretty(&actions)?);
    Ok(())
}

pub(super) fn show(file: Option<&Path>) -> Result<()> {
    let source = if let Some(path) = file {
        Some(
            kade_config::read_source(path)?
                .with_context(|| format!("File not found: {}", path.display()))?,
        )
    } else {
        kade_config::read_source(&kade_paths::config()?.join("config.lua"))?
    };
    let mut config = source
        .as_deref()
        .map(Config::parse)
        .transpose()?
        .unwrap_or_default();
    let mut shortcuts = config.take_shortcuts(|id| Invocation::parse(id).map(|_| ()), |_| ())?;
    shortcuts.install_defaults(|_| ())?;

    let mut modes = BTreeMap::new();
    let mut options = BTreeMap::new();
    for mode in shortcuts.modes() {
        modes.insert(&mode.name, mode.bindings().collect::<BTreeMap<_, _>>());
        options.insert(
            &mode.name,
            json!({"once": mode.once, "exclusive": mode.exclusive}),
        );
    }
    let keymap = json!({"bindings": shortcuts.effective_bindings(), "modes": modes, "mode_options": options, "show_hints": shortcuts.show_hints()});
    println!("{}", serde_json::to_string_pretty(&keymap)?);
    Ok(())
}

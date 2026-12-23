use super::{ColorSlot, Draft, Edits, Rgb};
use crate::actions::Command;
use crate::actions::shortcuts::KeyMatch;
use crate::settings::{Input, Source};
use anyhow::{Result, ensure};
use kade_config::commands::Builtin;
use kade_config::key::Modifiers;
use kade_config::theme::{Appearance, ThemeMode};
use std::fs;
use std::os::unix::fs::symlink;

#[test]
fn saves_typed_overrides_without_rewriting_lua_or_its_symlink() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("config.lua");
    let file = dir.path().join("preferences.lua");
    let lua = r##"
        local size = 15
        return {
            terminal = {font_size = size, font_family = "Lua font", line_height = 26},
            theme = {dark = {foreground = "#1A2B3C", palette = {[12] = "#FFCCEE"}}},
            workspace = {sidebar_width = 300},
            actions = {["Lua action"] = function() return {send = "hello"} end},
            shortcuts = {bindings = {["ctrl+g"] = "Lua action"}}
        }
    "##;
    fs::write(&file, lua)?;
    symlink(&file, &path)?;
    let initial = Input::read(dir.path())?;
    let new_family = "A \"font\" } -- [[ test";
    let mut edits = Edits {
        mode: Some(ThemeMode::Light),
        font_family: Some(new_family.into()),
        font_size: Some(18),
        ..Edits::default()
    };
    edits
        .colors_mut(Appearance::Light)
        .insert(ColorSlot::Background, Rgb::try_from("#2F3F4F".to_owned())?);
    edits
        .colors_mut(Appearance::Dark)
        .insert(ColorSlot::Ansi(12), Rgb::try_from("1248ab".to_owned())?);
    edits.save(dir.path(), &initial.edits)?;

    assert_eq!(fs::read_to_string(&file)?, lua);
    assert_eq!(fs::read_link(&path)?, file);
    let (config, mut shortcuts) = Input::read(dir.path())?.parse()?;
    assert_eq!(config.theme.mode(), "light");
    assert_eq!(config.theme.resolve(false).terminal.background, 0x2f_3f_4f);
    assert_eq!(
        config.theme.scheme(Appearance::Dark).terminal.foreground,
        0x1a_2b_3c
    );
    assert_eq!(
        config.theme.scheme(Appearance::Dark).terminal.palette[&12],
        0x12_48_ab
    );
    assert_eq!(config.terminal.font_family.as_deref(), Some(new_family));
    assert_eq!(config.terminal.font_size, Some(18));
    assert_eq!(config.terminal.line_height, Some(26.));
    assert_eq!(config.workspace.sidebar_width, Some(300));
    assert!(
        matches!(shortcuts.key("g", Modifiers::CONTROL, false), KeyMatch::Run(Command::CustomAction(ref name)) if name == "Lua action")
    );
    Ok(())
}

#[test]
fn shortcut_replacement_and_reset_keep_lua_modes_and_default_aliases_consistent() -> Result<()> {
    let source = Source::Lua(
        r#"
        return {shortcuts = {
            bindings = {["ctrl+g"] = "window.new"},
            modes = {edit = {bindings = {["ctrl+g"] = "window.new"}}}
        }}
    "#
        .into(),
    );
    let mut draft = Draft::try_new(&source, Edits::default())?;
    let action = Builtin::NewTab;
    let modifier = if cfg!(target_os = "macos") {
        Modifiers::PLATFORM
    } else {
        Modifiers::ALT
    };
    assert_eq!(draft.shortcuts.hint(action.invocation()), "ctrl+g");

    draft.assign(action, Some("ctrl+f12".into()))?;
    assert_eq!(draft.shortcuts.hint(action.invocation()), "ctrl+f12");
    assert!(matches!(
        draft.shortcuts.key("f12", Modifiers::CONTROL, false),
        KeyMatch::Run(Command::Action(Builtin::NewTab))
    ));
    assert!(matches!(
        draft.shortcuts.key("g", Modifiers::CONTROL, false),
        KeyMatch::Default
    ));
    assert!(matches!(
        draft.shortcuts.key("t", modifier, false),
        KeyMatch::Unbound
    ));
    assert_eq!(
        draft.shortcuts.modes()[0].bindings().next(),
        Some(("ctrl+g", Some("window.new")))
    );
    assert!(
        draft
            .assign(Builtin::NewSession, Some("ctrl+f12".into()))
            .is_err()
    );
    assert_eq!(draft.shortcuts.hint(action.invocation()), "ctrl+f12");

    draft.assign(action, None)?;
    assert_eq!(draft.shortcuts.hint(action.invocation()), "ctrl+g");
    assert!(matches!(
        draft.shortcuts.key("g", Modifiers::CONTROL, false),
        KeyMatch::Run(Command::Action(Builtin::NewTab))
    ));
    assert!(matches!(
        draft.shortcuts.key("t", modifier, false),
        KeyMatch::Default
    ));
    Ok(())
}

#[test]
fn save_rejects_conflicts_without_overwriting_either_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let initial = Input::read(dir.path())?;
    let mut draft = Draft::try_new(&initial.lua, initial.edits)?;
    draft.assign(Builtin::NewTab, Some("ctrl+f12".into()))?;
    let lua = r#"return { shortcuts = { bindings = { ["ctrl+f12 > x"] = "session.new" } } }"#;
    let path = dir.path().join("config.lua");
    fs::write(&path, lua)?;
    let result = draft.edits.save(dir.path(), &draft.saved);
    let error = result.err().expect("the new Lua shortcut owns this prefix");
    assert!(error.to_string().contains("already assigned"), "{error:#}");
    assert_eq!(fs::read_to_string(&path)?, lua);
    assert!(!dir.path().join(super::FILE).exists());

    let first = Edits {
        font_size: Some(19),
        ..Edits::default()
    };
    first.save(dir.path(), &draft.saved)?;
    let second = Edits {
        font_size: Some(20),
        ..Edits::default()
    };
    let error = second
        .save(dir.path(), &draft.saved)
        .err()
        .expect("stale writer");
    assert!(
        error.to_string().contains("Saved settings changed"),
        "{error:#}"
    );
    let (config, _) = Input::read(dir.path())?.parse()?;
    assert_eq!(config.terminal.font_size, Some(19));
    Ok(())
}

#[test]
fn concurrent_lua_changes_apply_with_a_nonconflicting_edit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let initial = Input::read(dir.path())?;
    let lua = "return {workspace = {sidebar_width = 280}, terminal = {font_size = 20}}";
    let path = dir.path().join("config.lua");
    fs::write(&path, lua)?;

    let edits = Edits {
        font_size: Some(16),
        ..Edits::default()
    };
    edits.save(dir.path(), &initial.edits)?;
    let saved = Input::read(dir.path())?;
    let (config, _) = saved.parse()?;
    assert_eq!(config.workspace.sidebar_width, Some(280));
    assert_eq!(config.terminal.font_size, Some(16));
    assert_eq!(fs::read_to_string(path)?, lua);

    let invalid = Edits {
        font_size: Some(41),
        ..Edits::default()
    };
    ensure!(invalid.save(dir.path(), &saved.edits).is_err());
    assert_eq!(
        Input::read(dir.path())?.parse()?.0.terminal.font_size,
        Some(16)
    );
    Ok(())
}

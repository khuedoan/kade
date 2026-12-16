use super::{Engine, KeyMatch};
use crate::Config;
use crate::commands::{Builtin, Direction, Invocation};
use crate::key::{Chord, Key, Modifiers, PhysicalKey};
use crate::lua::Result;
use std::time::Instant;

#[test]
fn every_default_key_resolves_to_exactly_one_action() {
    let mut seen = Vec::new();
    for &action in Builtin::ALL {
        for label in action.keys() {
            let chord = Chord::parse(&super::key_name(label)).unwrap();
            assert!(!seen.contains(&chord), "Duplicate shortcut {label}");
            let Key::Logical(key) = &chord.key else {
                panic!("Invalid default key")
            };

            assert_eq!(
                Invocation::shortcut(key, chord.modifiers),
                Some(Invocation::Builtin(action))
            );
            seen.push(chord);
        }
    }
}

#[test]
fn a_shadowed_primary_key_leaves_the_alias_available() -> Result<()> {
    let mut config = Config::parse(
        r#"return {shortcuts={bindings={
        ["cmd+h"]=false, ["cmd+l"]=false, ["alt+h > l"]="window.new", ["alt+l"]=false, ["alt+right"]=false,
        ["alt+s"]="pane.find"
    }}}"#,
    )?;
    let keys = config.take_shortcuts(Builtin::parse, |_| unreachable!())?;

    for (action, hint) in [
        (
            Builtin::Focus(Direction::Left),
            if cfg!(target_os = "macos") {
                "Cmd Alt Left"
            } else {
                "Alt Left"
            },
        ),
        (
            Builtin::Focus(Direction::Right),
            if cfg!(target_os = "macos") {
                "Cmd Alt Right"
            } else {
                ""
            },
        ),
        (Builtin::NewTab, "alt+h > l"),
        (Builtin::FindPane, "alt+s"),
        (
            Builtin::ToggleSidebar,
            if cfg!(target_os = "macos") {
                "Cmd /"
            } else {
                ""
            },
        ),
    ] {
        assert_eq!(keys.hint(action.invocation()), hint);
    }

    Ok(())
}

#[test]
fn sequence_hints_follow_the_active_mode_and_pending_chords() -> Result<()> {
    let mut config = Config::parse(
        r#"return { shortcuts = {
        bindings = { ["ctrl+b > t"] = "window.new", ["ctrl+b > p"] = "palette.open", r = "mode.enter resize" },
        modes = { resize = { bindings = { ["g > s > g"] = "pane.resize grow", ["g > b"] = "pane.balance", x = false } } },
    }}"#,
    )?;
    let mut keys = config.take_shortcuts(|name| Some(name.to_owned()), |name| name)?;
    let plain = Modifiers::default();
    let control = Modifiers::CONTROL;

    assert_eq!(keys.next_keys(false).count(), 0);
    keys.key("b", control, true);
    assert_eq!(
        keys.next_keys(true).collect::<Vec<_>>(),
        [("p", "palette.open")]
    );

    keys.clear();
    keys.key("b", control, false);
    assert_eq!(keys.next_keys(false).count(), 2);
    keys.key("escape", plain, false);
    assert_eq!(keys.next_keys(false).count(), 0);

    keys.key("r", plain, false);
    assert_eq!(keys.next_keys(false).count(), 2);
    keys.key("g", plain, false);
    assert_eq!(
        keys.next_keys(false).collect::<Vec<_>>(),
        [("b", "pane.balance"), ("s > g", "pane.resize grow")]
    );

    keys.key("s", plain, false);
    assert_eq!(
        keys.next_keys(false).collect::<Vec<_>>(),
        [("g", "pane.resize grow")]
    );

    Ok(())
}

#[test]
fn escape_cancels_the_sequence_before_leaving_a_shortcut_mode() -> Result<()> {
    let mut config = Config::parse(
        r#"return { shortcuts = {
            bindings = { r = "mode.enter resize" },
            modes = { resize = { bindings = { ["g > s"] = "pane.resize grow", b = "pane.balance" } } },
        }}"#,
    )?;
    let mut keys = config.take_shortcuts(|name| Some(name.to_owned()), |name| name)?;
    let plain = Modifiers::empty();

    keys.key("r", plain, false);
    keys.key("g", plain, false);
    assert!(keys.waiting());

    assert!(matches!(
        keys.key("escape", plain, false),
        KeyMatch::Pending
    ));
    assert!(!keys.waiting());
    assert_eq!(keys.mode_name(), Some("resize"));
    assert!(matches!(keys.key("b", plain, false), KeyMatch::Run(name) if name == "pane.balance"));

    keys.key("escape", plain, false);
    assert_eq!(keys.mode_name(), None);

    Ok(())
}

#[test]
fn hiding_hints_does_not_disable_shortcuts() -> Result<()> {
    let mut config = Config::parse(
        r#"return {shortcuts={show_hints=false,bindings={["g > t"]="window.new"}}}"#,
    )?;
    let mut keys = config.take_shortcuts(|name| Some(name.to_owned()), |name| name)?;

    keys.key("g", Modifiers::default(), false);
    assert_eq!(keys.next_keys(false).count(), 0);
    assert!(matches!(
        keys.key("t", Modifiers::default(), false),
        KeyMatch::Run(_)
    ));

    Ok(())
}

#[test]
fn only_active_positions_can_override_a_window_shortcut() -> Result<()> {
    let mut config = Config::parse(
        r#"return { shortcuts = {
            bindings = {
                ["g > ctrl+physical:16"] = "window.new",
                ["ctrl+physical:30"] = false,
                r = "mode.enter resize",
            },
            modes = { resize = { once = true, bindings = { ["ctrl+physical:16"] = "pane.balance" } } },
        } }"#,
    )?;
    let mut keys = config.take_shortcuts(|name| Some(name.to_owned()), |name| name)?;
    let control = Modifiers::CONTROL;
    let position = PhysicalKey::from_evdev(16, control).expect("Q position");
    let disabled = PhysicalKey::from_evdev(30, control).expect("A position");
    assert!(keys.binds_position(disabled), "respect a disabled position");
    assert!(!keys.binds_position(position), "no active sequence or mode");

    keys.key("g", Modifiers::empty(), false);
    assert!(
        keys.binds_position(position),
        "the next chord can override a window shortcut"
    );
    assert!(
        keys.waiting(),
        "checking the position must preserve the prefix"
    );
    keys.pending.as_mut().expect("pending shortcut").deadline = Instant::now();
    assert!(
        !keys.binds_position(position),
        "an expired sequence has no priority"
    );

    keys.key("r", Modifiers::empty(), false);
    assert!(keys.binds_position(position), "resize is active");
    assert!(matches!(
        keys.key_with_physical("a", control, Some(position), false),
        KeyMatch::Run(command) if command == "pane.balance"
    ));
    assert!(
        !keys.binds_position(position),
        "the one-shot mode is complete"
    );
    Ok(())
}

#[test]
fn physical_chords_follow_the_position_and_take_priority_in_the_same_mode() -> Result<()> {
    let mut config = Config::parse(
        r#"return {shortcuts={bindings={
            ["ctrl+physical:16 > media_next"]="window.new",
            ["ctrl+q"]="palette.open",
            ["shift+physical:2"]="pane.balance",
        }}}"#,
    )?;
    let mut keys = config.take_shortcuts(|name| Some(name.to_owned()), |name| name)?;
    let plain = Modifiers::default();
    let control = Modifiers::CONTROL;
    let shift = Modifiers::SHIFT;

    assert!(matches!(
        keys.key_with_physical("a", control, PhysicalKey::from_evdev(16, control), false),
        KeyMatch::Pending
    ));
    assert!(
        matches!(keys.key("media_next", plain, false), KeyMatch::Run(name) if name == "window.new")
    );

    assert!(matches!(
        keys.key_with_physical("q", control, PhysicalKey::from_evdev(16, control), false),
        KeyMatch::Pending
    ));

    keys.clear();
    assert!(matches!(keys.key("q", control, false), KeyMatch::Run(name) if name == "palette.open"));

    assert!(matches!(
        keys.key_with_physical("!", plain, PhysicalKey::from_evdev(2, shift), false),
        KeyMatch::Run(name) if name == "pane.balance"
    ));

    Ok(())
}

#[test]
fn the_palette_only_offers_continuations_of_the_preferred_key() -> Result<()> {
    let mut config = Config::parse(
        r#"return { shortcuts = { bindings = {
            ["ctrl+b > a"] = "window.new",
            ["ctrl+b > p"] = "palette.open",
            ["ctrl+physical:12 > a"] = "window.new",
            ["ctrl+physical:15 > a"] = "window.new",
            ["ctrl+physical:15 > f"] = "palette.open",
        } } }"#,
    )?;
    let mut keys = config.take_shortcuts(Builtin::parse, |_| unreachable!())?;
    let control = Modifiers::CONTROL;
    let plain = Modifiers::empty();

    assert!(matches!(
        keys.key_with_physical("b", control, PhysicalKey::from_evdev(12, control), true),
        KeyMatch::Unbound
    ));
    assert!(!keys.waiting());

    for (physical, next) in [(PhysicalKey::from_evdev(15, control), "f"), (None, "p")] {
        assert!(matches!(
            keys.key_with_physical("b", control, physical, true),
            KeyMatch::Pending
        ));
        assert!(keys.next_keys(true).eq([(next, "palette.open")]));
        assert!(matches!(
            keys.key(next, plain, true),
            KeyMatch::Run(Builtin::OpenCommandPalette)
        ));
    }

    Ok(())
}

#[test]
fn an_expired_sequence_no_longer_claims_escape() -> Result<()> {
    let mut config = Config::parse(
        r#"return { shortcuts = {
            bindings = { r = "mode.enter resize" },
            modes = { resize = { bindings = { ["g > s"] = "Grow", ["physical:1"] = "Help" } } },
        }}"#,
    )?;
    let mut keys = config.take_shortcuts(|name| Some(name.to_owned()), |name| name)?;
    let plain = Modifiers::empty();

    keys.key("r", plain, false);
    keys.key("g", plain, false);

    let escape = |keys: &mut Engine<String>| {
        keys.key_with_physical("escape", plain, PhysicalKey::from_evdev(1, plain), false)
    };
    assert!(matches!(escape(&mut keys), KeyMatch::Pending));
    assert!(!keys.waiting());
    assert!(matches!(escape(&mut keys), KeyMatch::Run(name) if name == "Help"));

    keys.key("g", plain, false);
    assert!(keys.waiting());
    keys.pending.as_mut().unwrap().deadline = Instant::now();
    keys.key("escape", plain, false);
    assert!(!keys.waiting());
    assert_eq!(keys.mode_name(), None);

    Ok(())
}

#[test]
fn a_failed_palette_sequence_returns_plain_text_to_the_search_field() -> Result<()> {
    let mut config = Config::parse(
        r#"return {shortcuts={bindings={
            ["ctrl+b > p"]="palette.open", q="palette.open"
        }}}"#,
    )?;
    let mut keys = config.take_shortcuts(Builtin::parse, |_| unreachable!())?;
    let plain = Modifiers::empty();

    keys.key("b", Modifiers::CONTROL, true);
    assert!(keys.waiting());
    assert!(matches!(keys.key("q", plain, true), KeyMatch::Default));
    assert!(!keys.waiting());

    assert!(matches!(
        keys.key("Q", plain, false),
        KeyMatch::Run(Builtin::OpenCommandPalette)
    ));

    Ok(())
}

#[test]
fn lean_shortcut_modes() -> Result<()> {
    for line in include_str!("../../tests/fixtures/shortcuts.tsv").lines() {
        let [parent, child, exclusive, trace, result, stack, waiting] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let mut config = Config::parse(&format!(
            r#"return {{ shortcuts = {{
            bindings = {{
                a = "mode.enter parent", b = "mode.enter child",
                w = "global", ["g > w"] = "global"
            }},
            modes = {{
                parent = {{ once = {parent}, exclusive = false,
                    bindings = {{ p = "parent", ["g > p"] = "parent" }} }},
                child = {{ once = {child}, exclusive = {exclusive},
                    bindings = {{ c = "child", ["g > c"] = "child" }} }},
            }},
        }} }}"#
        ))?;

        let mut keys = config.take_shortcuts(|name| Some(name.to_owned()), |name| name)?;
        let plain = Modifiers::empty();

        let mut outcome = KeyMatch::Default;
        for name in ["a", "b"].into_iter().chain(trace.split_terminator(',')) {
            let key = match name {
                "parent" => "p",
                "child" => "c",
                "global" => "w",
                "unknown" => "z",
                other => other,
            };
            outcome = keys.key(key, plain, false);
        }

        let actual = match &outcome {
            KeyMatch::Default => "default",
            KeyMatch::Unbound => "unbound",
            KeyMatch::Pending => "pending",
            KeyMatch::Run(command) => command,
        };
        assert_eq!(actual, result, "{line}");
        assert_eq!(keys.waiting(), waiting.parse::<bool>().unwrap(), "{line}");

        keys.clear();
        for name in stack.split_terminator(',') {
            assert_eq!(keys.mode_name(), Some(name), "{line}");
            keys.key("escape", plain, false);
        }

        assert_eq!(keys.mode_name(), None, "{line}");
    }

    Ok(())
}

mod hotkeys;

pub(crate) use self::hotkeys::check_hotkeys;
const WINDOW_SHORTCUTS: [(&str, &str); 5] = [
    ("cmd+q", "Quit Kade"),
    ("cmd+alt+h", "Hide Others"),
    ("cmd+m", "Minimize"),
    ("cmd+ctrl+f", "Toggle Full Screen"),
    ("cmd+shift+w", "Close Window"),
];

pub(crate) fn window_shortcut_owner(key: &str) -> Option<&'static str> {
    use kade_config::key;
    use kade_protocol::terminal::KeyAction;
    let event = key::input(key, KeyAction::Press).ok()?;
    WINDOW_SHORTCUTS.iter().find_map(|&(default, owner)| {
        let default = key::input(default, KeyAction::Press).ok()?;
        (event.key == default.key && event.modifiers == default.modifiers).then_some(owner)
    })
}

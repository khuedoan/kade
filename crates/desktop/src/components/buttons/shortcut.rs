use gpui::{Keystroke, OperatingSystem};

pub(crate) fn shortcut_label(label: &str, os: OperatingSystem) -> String {
    if label.is_empty() {
        return String::new();
    }

    let mut text = String::new();
    let mac = os == OperatingSystem::Mac;
    for (index, chord) in label.split('>').enumerate() {
        if index != 0 {
            text.push_str(" → ");
        }

        let mut name = chord.trim().to_ascii_lowercase();
        if name.contains('+') {
            name.retain(|c| !c.is_whitespace());
        }
        let source = name.replace([' ', '+'], "-");
        let Ok(key) = Keystroke::parse_with_os(&source, os) else {
            return label.to_owned();
        };

        let m = key.modifiers;
        let modifiers = if mac {
            [
                (m.control, "⌃"),
                (m.alt, "⌥"),
                (m.shift, "⇧"),
                (m.platform, "⌘"),
            ]
        } else {
            [
                (m.platform, "Super+"),
                (m.control, "Ctrl+"),
                (m.alt, "Alt+"),
                (m.shift, "Shift+"),
            ]
        };
        for (pressed, symbol) in modifiers {
            if pressed {
                text.push_str(symbol);
            }
        }

        push_key(&mut text, &key.key, mac);
    }
    text
}

fn push_key(text: &mut String, key: &str, mac: bool) {
    let label = match key {
        "enter" if mac => "↩",
        "tab" if mac => "⇥",
        "left" if mac => "←",
        "right" if mac => "→",
        "up" if mac => "↑",
        "down" if mac => "↓",
        "escape" if mac => "⎋",
        "backspace" if mac => "⌫",
        "↑" if !mac => "Up",
        "↓" if !mac => "Down",
        "escape" => "Esc",
        "pageup" => "Page Up",
        "pagedown" => "Page Down",
        "" => "Space",
        "_" => "_",
        name => {
            if let Some(code) = name.strip_prefix("physical:") {
                text.push_str("Position ");
                text.push_str(code);
                return;
            }
            for (index, word) in name.split('_').enumerate() {
                if index != 0 {
                    text.push(' ');
                }
                let mut chars = word.chars();
                if let Some(first) = chars.next() {
                    text.push(first.to_ascii_uppercase());
                    text.push_str(chars.as_str());
                }
            }
            return;
        }
    };
    text.push_str(label);
}

#[cfg(test)]
mod tests {
    use super::shortcut_label;
    use gpui::OperatingSystem::{Linux, Mac};

    #[test]
    fn mac_shortcuts_use_menu_order_and_symbols() {
        assert_eq!(shortcut_label("Cmd Shift Enter", Mac), "⇧⌘↩");
        assert_eq!(shortcut_label("Cmd Alt Left", Mac), "⌥⌘←");
        assert_eq!(shortcut_label("ctrl+shift+tab", Mac), "⌃⇧⇥");
        assert_eq!(shortcut_label("cmd+;>tab>n", Mac), "⌘; → ⇥ → N");
    }

    #[test]
    fn shortcut_labels_keep_each_stroke_and_key_position() {
        assert_eq!(shortcut_label("", Linux), "");
        assert_eq!(shortcut_label("Alt ↑", Linux), "Alt+Up");
        assert_eq!(shortcut_label("ctrl+ >_", Linux), "Ctrl+Space → _");
        assert_eq!(shortcut_label("Ctrl Shift Tab", Linux), "Ctrl+Shift+Tab");
        assert_eq!(shortcut_label("ctrl + f12 > - > ?", Mac), "⌃F12 → - → ?");
        assert_eq!(shortcut_label("g > p", Linux), "G → P");
        assert_eq!(
            shortcut_label("cmd+physical:16", Linux),
            "Super+Position 16"
        );
        assert_eq!(shortcut_label("super+1", Linux), "Super+1");
        assert_eq!(shortcut_label("ctrl+-", Linux), "Ctrl+-");
        assert_eq!(shortcut_label("alt+pageup", Linux), "Alt+Page Up");
        assert_eq!(
            shortcut_label("shift+media_play_pause", Linux),
            "Shift+Media Play Pause"
        );
        assert_eq!(shortcut_label("Secondary Enter", Mac), "⌘↩");
        assert_eq!(shortcut_label("Secondary Enter", Linux), "Ctrl+Enter");
    }
}

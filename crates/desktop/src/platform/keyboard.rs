//! Convert a GPUI key event to the key names and positions used by Kade.

use gpui::{KeyDownEvent, Keystroke, Modifiers, NativeKeyCode};
use kade_config::key::option::{
    AppleKeyboardLayout, OptionKeyBehavior, OptionKeyMode, OptionKeySides,
};
use kade_config::key::{self, PhysicalKey};

pub(crate) fn option_key_mode(
    behavior: OptionKeyBehavior,
    key: &Keystroke,
    cx: &gpui::App,
) -> Option<OptionKeyMode> {
    if !cfg!(target_os = "macos") || !key.modifiers.alt {
        return None;
    }

    #[cfg(not(target_os = "macos"))]
    let sides = OptionKeySides::Unknown;
    #[cfg(target_os = "macos")]
    let sides = match key.alt_side {
        Some(gpui::AltSide::Left) => OptionKeySides::Left,
        Some(gpui::AltSide::Right) => OptionKeySides::Right,
        Some(gpui::AltSide::Both) => OptionKeySides::Both,
        None => OptionKeySides::Unknown,
    };
    let layout = AppleKeyboardLayout::from_input_source(cx.keyboard_layout().id());
    Some(behavior.resolve(layout, sides))
}

pub(crate) fn key_modifiers(value: Modifiers) -> key::Modifiers {
    let mut modifiers = key::Modifiers::empty();
    modifiers.set(key::Modifiers::SHIFT, value.shift);
    modifiers.set(key::Modifiers::ALT, value.alt);
    modifiers.set(key::Modifiers::CONTROL, value.control);
    modifiers.set(key::Modifiers::PLATFORM, value.platform);
    modifiers
}

pub(crate) fn physical_key(event: &KeyDownEvent) -> Option<PhysicalKey> {
    if event.prefer_character_input || event.keystroke.modifiers.function {
        return None;
    }

    let key = event.physical_key?;
    let code = match key.code {
        NativeKeyCode::Evdev(code) => code,
        NativeKeyCode::Mac(code) => u32::from(*MAC_TO_EVDEV.get(usize::from(code))?),
    };

    PhysicalKey::from_evdev(code, key_modifiers(key.modifiers))
}

// HIToolbox Events.h virtual key codes index the Linux input-event-codes.h positions.
// Zero is reserved in evdev. AppKit delivers modifier changes separately.
const MAC_TO_EVDEV: [u8; 128] = [
    30, 31, 32, 33, 35, 34, 44, 45, // 0x00  A S D F H G Z X
    46, 47, 86, 48, 16, 17, 18, 19, // 0x08  C V 102ND B Q W E R
    21, 20, 2, 3, 4, 5, 7, 6, // 0x10  Y T 1 2 3 4 6 5
    13, 10, 8, 12, 9, 11, 27, 24, // 0x18  EQUAL 9 7 MINUS 8 0 RIGHTBRACE O
    22, 26, 23, 25, 28, 38, 36, 40, // 0x20  U LEFTBRACE I P ENTER L J APOSTROPHE
    37, 39, 43, 51, 53, 49, 50, 52, // 0x28  K SEMICOLON BACKSLASH COMMA SLASH N M DOT
    15, 57, 41, 14, 0, 1, 0, 0, // 0x30  TAB SPACE GRAVE BACKSPACE - ESC - -
    0, 0, 0, 0, 0, 0, 0, 0, // 0x38  - - - - - - - -
    187, 83, 0, 55, 0, 78, 0, 69, // 0x40  F17 KPDOT - KPASTERISK - KPPLUS - NUMLOCK
    115, 114, 113, 98, 96, 0, 74,
    188, // 0x48  VOLUMEUP VOLUMEDOWN MUTE KPSLASH KPENTER - KPMINUS F18
    189, 117, 82, 79, 80, 81, 75, 76, // 0x50  F19 KPEQUAL KP0 KP1 KP2 KP3 KP4 KP5
    77, 71, 190, 72, 73, 124, 89, 121, // 0x58  KP6 KP7 F20 KP8 KP9 YEN RO KPCOMMA
    63, 64, 65, 61, 66, 67, 123, 87, // 0x60  F5 F6 F7 F3 F8 F9 HANJA F11
    122, 183, 186, 184, 0, 68, 127, 88, // 0x68  HANGEUL F13 F16 F14 - F10 COMPOSE F12
    0, 185, 110, 102, 104, 111, 62, 107, // 0x70  - F15 INSERT HOME PAGEUP DELETE F4 END
    60, 109, 59, 105, 106, 108, 103, 0, // 0x78  F2 PAGEDOWN F1 LEFT RIGHT DOWN UP -
];

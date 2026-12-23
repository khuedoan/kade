pub(crate) mod badge;
pub(crate) mod folders;
pub(crate) mod handoff;
mod hotkeys;
mod link;
mod local_directory;
mod scripting;

pub(crate) use self::hotkeys::check_hotkeys;
pub(crate) use self::link::SessionLink;
use gpui::{ActivationPolicy, App, Global, KeyBinding, Menu, MenuItem, Window, WindowHandle};
use kade_config::commands::Builtin;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationDelegate as _, NSHapticFeedbackManager, NSHapticFeedbackPattern,
    NSHapticFeedbackPerformanceTime, NSImage, NSMenuItem, NSSquareStatusItemLength, NSStatusBar,
    NSStatusItem, NSView, NSWorkspace,
};
use objc2_foundation::{NSCopying as _, ns_string};
use objc2_quartz_core::CAMetalLayer;
use raw_window_handle::RawWindowHandle;
#[cfg(feature = "frame-trace")]
use std::env;

pub(crate) fn alignment_feedback() {
    use objc2_app_kit::NSHapticFeedbackPerformer as _;

    if cfg!(test) {
        return;
    }

    NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(
        NSHapticFeedbackPattern::Alignment,
        NSHapticFeedbackPerformanceTime::Now,
    );
}

pub(crate) fn native_view(window: &Window) -> Option<Retained<NSView>> {
    use raw_window_handle::HasWindowHandle;

    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };

    #[expect(unsafe_code, reason = "AppKit exposes the view as a raw pointer")]
    // SAFETY: GPUI holds the main-thread view alive while we retain it.
    unsafe {
        Retained::retain(appkit.ns_view.cast::<NSView>().as_ptr())
    }
}

pub(crate) fn configure_metal(window: &Window) {
    let Some(view) = native_view(window) else {
        return;
    };
    if let Some(layer) = view.layer()
        && let Some(metal) = layer.downcast_ref::<CAMetalLayer>()
    {
        // A third drawable can add a frame of latency under continuous output.
        let count = 2;
        #[cfg(feature = "frame-trace")]
        let count = match env::var_os("KADE_METAL_DRAWABLES").as_deref() {
            Some(value) if value == "3" => 3,
            _ => count,
        };
        metal.setMaximumDrawableCount(count);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, gpui::Action)]
#[action(no_json)]
pub(crate) struct MenuCommand(pub(crate) Builtin);

gpui::actions!(
    macos,
    [
        #[derive(Eq)]
        Quit,
        #[derive(Eq)]
        Hide,
        #[derive(Eq)]
        HideOthers,
        #[derive(Eq)]
        ShowAll,
        #[derive(Eq)]
        Minimize,
        #[derive(Eq)]
        Zoom,
        #[derive(Eq)]
        FullScreen,
        #[derive(Eq)]
        CloseWindow
    ]
);

#[derive(Clone, Debug, PartialEq, Eq, gpui::Action)]
#[action(no_json)]
struct Activate(Option<Builtin>);

struct MenuBar(Retained<NSStatusItem>);

impl Global for MenuBar {}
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

pub(crate) const SHORTCUT_CONTEXT: &str = "ShortcutOwner";

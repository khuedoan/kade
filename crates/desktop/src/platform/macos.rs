pub(crate) mod badge;
pub(crate) mod folders;
pub(crate) mod handoff;
mod hotkeys;
mod link;
mod local_directory;
mod scripting;

pub(crate) use self::hotkeys::check_hotkeys;
pub(crate) use self::link::SessionLink;
use crate::actions::shortcuts::Shortcuts;
use crate::hosts::{HostDeck, RemoteConnections};
use crate::platform::keyboard::physical_key;
use gpui::{ActivationPolicy, App, Global, KeyBinding, Menu, MenuItem, Window, WindowHandle};
use kade_config::commands::Builtin;
use kade_config::{MacIcon, Workspace, shortcuts};
use kade_protocol::api::window::SplitDirection;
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
use std::rc::Rc;
use std::slice;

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

pub(crate) fn update_motion_preference(cx: &mut App) {
    cx.set_reduce_motion(NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion());
}

#[derive(Clone, Debug, PartialEq, Eq, gpui::Action)]
#[action(no_json)]
struct Activate(Option<Builtin>);

fn front_window(cx: &App) -> Option<WindowHandle<HostDeck>> {
    let live = cx.windows();
    cx.window_stack()
        .unwrap_or_default()
        .into_iter()
        .filter(|window| live.contains(window))
        .chain(live.iter().copied())
        .find_map(|window| window.downcast::<HostDeck>())
}

struct MenuBar(Retained<NSStatusItem>);

impl Global for MenuBar {}

impl MenuBar {
    fn update(cx: &mut App, icon: MacIcon) {
        if icon == MacIcon::Dock {
            if cx.has_global::<Self>() {
                NSStatusBar::systemStatusBar().removeStatusItem(&cx.remove_global::<Self>().0);
            }
        } else {
            let mtm = MainThreadMarker::new().expect("GPUI runs on the main thread");
            let app = NSApplication::sharedApplication(mtm);
            let Some(menu) = app
                .delegate()
                .and_then(|delegate| delegate.applicationDockMenu(&app))
            else {
                tracing::warn!("Kade menu unavailable");
                return;
            };
            if !cx.has_global::<Self>() {
                let item =
                    NSStatusBar::systemStatusBar().statusItemWithLength(NSSquareStatusItemLength);
                if let Some(button) = item.button(mtm) {
                    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                        ns_string!("terminal"),
                        Some(ns_string!("Kade")),
                    );
                    button.setImage(image.as_deref());
                }
                cx.set_global(Self(item));
            }
            let menu = menu.copy();
            menu.addItem(&NSMenuItem::separatorItem(mtm));
            #[expect(unsafe_code, reason = "AppKit requires a validated action selector")]
            // SAFETY: NSApplication implements terminate: with the menu action signature.
            unsafe {
                menu.addItemWithTitle_action_keyEquivalent(
                    ns_string!("Quit Kade"),
                    Some(sel!(terminate:)),
                    ns_string!("q"),
                );
            }
            cx.global::<Self>().0.setMenu(Some(&menu));
        }
        cx.set_activation_policy(if icon == MacIcon::MenuBar {
            ActivationPolicy::Accessory
        } else {
            ActivationPolicy::Regular
        });
    }
}

pub(crate) fn configure(
    cx: &mut App,
    settings: &Workspace,
    shortcuts: &Shortcuts,
) -> anyhow::Result<()> {
    hotkeys::apply(settings, cx)?;
    set_menus(cx, shortcuts);
    MenuBar::update(cx, settings.macos_icon);
    badge::configure(cx, settings);
    Ok(())
}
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

fn window_bindings_with_shortcut_context(
    key: &'static str,
    action: impl gpui::Action,
) -> [KeyBinding; 2] {
    [
        KeyBinding::new(key, action, None),
        KeyBinding::new(key, gpui::NoAction, Some(SHORTCUT_CONTEXT)),
    ]
}

fn window_bindings(shortcuts: &Shortcuts) -> impl Iterator<Item = KeyBinding> {
    let [quit, hide, minimize, full_screen, close] = WINDOW_SHORTCUTS.map(|(key, _)| key);
    [
        (quit, window_bindings_with_shortcut_context("cmd-q", Quit)),
        (
            hide,
            window_bindings_with_shortcut_context("cmd-alt-h", HideOthers),
        ),
        (
            minimize,
            window_bindings_with_shortcut_context("cmd-m", Minimize),
        ),
        (
            full_screen,
            window_bindings_with_shortcut_context("cmd-ctrl-f", FullScreen),
        ),
        (
            close,
            window_bindings_with_shortcut_context("cmd-shift-w", CloseWindow),
        ),
    ]
    .into_iter()
    .filter_map(|(hint, bindings)| (!shortcuts.shadows(hint)).then_some(bindings))
    .flatten()
}

pub(crate) fn window_action(
    event: &gpui::KeyDownEvent,
    shortcuts: &Shortcuts,
    cx: &App,
) -> Option<Box<dyn gpui::Action>> {
    let key = &event.keystroke;
    if !key.modifiers.platform {
        return None;
    }

    let (bindings, _) = cx
        .key_bindings()
        .borrow()
        .bindings_for_input(slice::from_ref(key), &[]);
    let binding = bindings.first()?;
    if physical_key(event).is_some_and(|position| shortcuts.binds_position(position)) {
        return None;
    }
    Some(binding.action().boxed_clone())
}

fn bind_menu_shortcuts(cx: &mut App, shortcuts: &Shortcuts) {
    // The terminal handles key sequences, overrides and modal input. AppKit
    // also needs the current shortcuts to display them in the menu bar.
    let menu = gpui::KeyBindingContextPredicate::parse("MenuBar")
        .expect("MenuBar is a valid key binding context");
    let menu = Rc::new(menu);
    let bindings: Vec<_> = Builtin::ALL
        .iter()
        .filter_map(|&action| {
            let hint = shortcuts.hint(action.invocation());
            if hint.is_empty() || hint.contains('>') || hint.contains("physical:") {
                return None;
            }

            let keys = shortcuts::key_name(hint).replace('+', "-");
            KeyBinding::load(
                &keys,
                if action == Builtin::NewWindow {
                    Box::new(Activate(Some(action)))
                } else {
                    Box::new(MenuCommand(action))
                },
                Some(Rc::clone(&menu)),
                false,
                None,
                cx,
            )
            .ok()
        })
        .collect();

    cx.clear_key_bindings();
    cx.bind_keys(bindings);
    cx.bind_keys(window_bindings(shortcuts));
}

pub(crate) fn set_menus(cx: &mut App, shortcuts: &Shortcuts) {
    use MenuItem::Separator;

    bind_menu_shortcuts(cx, shortcuts);
    let item = |label: &'static str, action: Builtin| MenuItem::action(label, MenuCommand(action));

    cx.set_menus([
        Menu::new("Kade").items([
            item("Settings…", Builtin::OpenSettings),
            Separator,
            MenuItem::action("Hide Kade", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            Separator,
            item("Check for Updates…", Builtin::CheckForUpdates),
            MenuItem::action("Quit Kade", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Window", Activate(Some(Builtin::NewWindow))),
            item("New Tab", Builtin::NewTab),
            item("New Session…", Builtin::NewSession),
            item("Go to Directory…", Builtin::GoToDirectory),
            item("Add a Machine…", Builtin::ConnectToHost),
            Separator,
            item("Split Right", Builtin::Split(SplitDirection::Right)),
            item("Split Down", Builtin::Split(SplitDirection::Down)),
            item("Split Best Fit", Builtin::Split(SplitDirection::BestFit)),
            item("New Floating Terminal", Builtin::NewFloatingTerminal),
            Separator,
            item("Close Pane", Builtin::ClosePane),
            item("Close Tab", Builtin::CloseTab),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            item("Undo Close", Builtin::UndoClose),
            Separator,
            item("Copy", Builtin::CopyTerminalSelection),
            item("Paste", Builtin::PasteIntoTerminal),
            item("Select All", Builtin::SelectAllScrollback),
            Separator,
            item("Find…", Builtin::FindTerminalText),
            item("Enter Copy Mode", Builtin::EnterCopyMode),
        ]),
        Menu::new("View").items([
            item("Command Palette…", Builtin::OpenCommandPalette),
            item("Toggle Sidebar", Builtin::ToggleSidebar),
            item("Toggle Activity Sidebar", Builtin::ToggleActivitySidebar),
            item("Filter Sidebar…", Builtin::FilterSidebar),
            item("Tab Overview", Builtin::TabOverview),
            item("Activity", Builtin::Activity),
            item("Quick Preview", Builtin::QuickPreview),
            Separator,
            item("Toggle Focus Mode", Builtin::ToggleFocusMode),
            item("Zoom or Restore Pane", Builtin::ZoomOrRestorePane),
            item("Float or Dock Pane", Builtin::FloatOrDockPane),
            item("Balance Splits", Builtin::BalanceSplits),
            Separator,
            item("Larger Text", Builtin::IncreaseFontSize),
            item("Smaller Text", Builtin::DecreaseFontSize),
            item("Actual Size", Builtin::ResetFontSize),
            MenuItem::action("Toggle Full Screen", FullScreen),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            Separator,
            item("Previous Tab", Builtin::PreviousTab),
            item("Next Tab", Builtin::NextTab),
            item("Previous Pane", Builtin::PreviousPane),
            item("Next Pane", Builtin::NextPane),
            item("Find Pane…", Builtin::FindPane),
            item("Switch Session…", Builtin::SwitchSession),
        ]),
        Menu::new("Help").items([item("Getting Started", Builtin::GettingStarted)]),
    ]);
    set_dock_menu(cx);
}

fn set_dock_menu(cx: &App) {
    use MenuItem::Separator;

    let launch = |label: &'static str, action| MenuItem::action(label, Activate(Some(action)));
    cx.set_dock_menu(vec![
        MenuItem::action("Show Kade", Activate(None)),
        launch("Quick Terminal", Builtin::QuickTerminal),
        Separator,
        launch("New Window", Builtin::NewWindow),
        launch("New Tab", Builtin::NewTab),
        launch("New Session…", Builtin::NewSession),
        Separator,
        launch("Add a Machine…", Builtin::ConnectToHost),
        launch("Manage Machines…", Builtin::RemoteHosts),
    ]);
}

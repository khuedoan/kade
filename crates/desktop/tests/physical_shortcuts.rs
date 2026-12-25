//! Send synthetic events to a single offscreen view on the `AppKit` main thread.

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("The native AppKit test only runs on macOS.");
}

#[cfg(target_os = "macos")]
use appkit::main;

#[cfg(target_os = "macos")]
mod appkit {
    use anyhow::{Context as _, Result, ensure};
    use gpui::{AnyWindowHandle, AppContext as _, VisualTestAppContext};
    use kade_desktop::scene;
    use kade_terminal::{CellSize, Engine};
    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, msg_send};
    use objc2_app_kit::{
        NSApplication, NSEvent, NSEventModifierFlags as Flags, NSEventType, NSView,
    };
    use objc2_foundation::{NSPoint, NSRange, NSString, ns_string};
    use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
    use std::sync::Arc;

    pub(super) fn main() -> Result<()> {
        let mtm = MainThreadMarker::new().context("AppKit needs the main thread")?;
        let _application = NSApplication::sharedApplication(mtm);
        let mut cx = VisualTestAppContext::with_asset_source(
            gpui_platform::current_platform(false),
            Arc::new(kade_desktop::Icons),
        );
        cx.update(scene::prepare);
        cx.update(|cx| {
            scene::configure(
                r#"return { terminal = { option_key = "left_alt" }, shortcuts = { bindings = {
                ["cmd+physical:16"] = "window.new",
                ["ctrl+physical:30"] = "window.new",
                ["cmd+shift+physical:2"] = "window.new",
                ["physical:103"] = "window.new",
            } } }"#,
                cx,
            )
        })?;
        let window =
            cx.open_offscreen_window_default(|window, cx| cx.new(|cx| scene::new(window, cx)))?;
        cx.run_until_parked();
        let driver = window.update(&mut cx, |workspace, _, cx| workspace.driver(cx))?;
        let view = cx.update_window(window.into(), |_, window, cx| -> Result<_> {
            window.draw(cx).clear(cx);
            let handle = window.window_handle().ok().context("Fixture handle")?;
            let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
                anyhow::bail!("Expected an AppKit window")
            };
            #[expect(unsafe_code, reason = "GPUI exposes a borrowed NSView pointer")]
            // SAFETY: Retain GPUI's view on its main thread while the window is alive.
            unsafe { Retained::retain(handle.ns_view.cast::<NSView>().as_ptr()) }
                .context("AppKit view")
        })??;

        let number = view.window().context("Fixture window")?.windowNumber();
        compose_in_find(&mut cx, window.into(), &driver, &view, number)?;
        option_sides(&mut cx, window.into(), &driver, &view, number)?;

        let tabs = |cx: &mut VisualTestAppContext| {
            cx.run_until_parked();
            cx.update_window(window.into(), |_, w, cx| driver.state(w, cx).tabs)
        };
        let before = tabs(&mut cx)?;
        let command = key_down(number, Flags::Command, ns_string!("a"), 0x0c, false)?;
        ensure!(
            view.performKeyEquivalent(&command),
            "unhandled key equivalent"
        );
        view.keyDown(&command);
        let after = tabs(&mut cx)?;
        println!("AppKit Cmd + position 16, tabs before {before}, tabs after {after}");
        ensure!(
            after == before + 1,
            "Cmd at the Q position must open one tab"
        );

        let repeat = key_down(number, Flags::Command, ns_string!("a"), 0x0c, true)?;
        view.keyDown(&repeat);
        ensure!(
            tabs(&mut cx)? == after,
            "a repeated command opened another tab"
        );
        let control = key_down(number, Flags::Control, ns_string!("q"), 0, false)?;
        view.keyDown(&control);
        ensure!(
            tabs(&mut cx)? == after + 1,
            "AppKit code zero must select position 30"
        );
        let shifted = key_down(
            number,
            Flags::Command | Flags::Shift,
            ns_string!("!"),
            0x12,
            false,
        )?;
        view.keyDown(&shifted);
        ensure!(
            tabs(&mut cx)? == after + 2,
            "the position must retain Shift"
        );
        let up = key_down(number, Flags::Function, ns_string!("\u{f700}"), 0x7e, false)?;
        view.keyDown(&up);
        ensure!(
            tabs(&mut cx)? == after + 3,
            "the Up command must retain its position"
        );
        Ok(())
    }

    #[expect(unsafe_code, reason = "Send native text input to GPUI's private view")]
    fn compose_in_find(
        cx: &mut VisualTestAppContext,
        window: AnyWindowHandle,
        driver: &scene::Driver,
        view: &NSView,
        number: isize,
    ) -> Result<()> {
        let pane = cx
            .update_window(window, |_, w, cx| driver.state(w, cx).focus)?
            .context("Fixture terminal needs focus")?;
        cx.update(|cx| {
            driver.confirm_layout(cx)?;
            driver.apply(pane, scene::HostEvent::Ready, cx)
        })?;
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.draw(cx).clear(cx);
            ensure!(
                w.focused(cx).is_some(),
                "Fixture window needs keyboard focus"
            );
            ensure!(
                driver
                    .state(w, cx)
                    .panes
                    .iter()
                    .any(|state| state.id == pane && state.live),
                "Fixture terminal needs a live viewer"
            );
            Ok::<_, anyhow::Error>(())
        })??;

        let draw = |cx: &mut VisualTestAppContext| {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.refresh();
                w.draw(cx).clear(cx);
                driver.state(w, cx).find
            })
        };
        cx.update_window(window, |_, w, cx| {
            driver.command(scene::Builtin::FindTerminalText, w, cx);
        })?;
        ensure!(draw(cx)?.as_deref() == Some(""));
        let insert = |text: &NSString| {
            let none = NSRange::new(isize::MAX as usize, 0);
            // SAFETY: The live GPUI view accepts NSString and NSRange on the AppKit main thread.
            let _: () = unsafe { msg_send![view, insertText: text, replacementRange: none] };
        };
        insert(ns_string!("🐈東京"));
        // SAFETY: GPUI implements this NSTextInputClient selector with two UTF-16 ranges.
        unsafe {
            let _: () = msg_send![view, setMarkedText: ns_string!("にほん"),
                selectedRange: NSRange::new(0, 2), replacementRange: NSRange::new(2, 2)];
        }
        // SAFETY: GPUI returns the marked range by value as NSRange.
        let marked: NSRange = unsafe { msg_send![view, markedRange] };
        ensure!(
            marked == NSRange::new(2, 3),
            "Invalid marked range {marked:?}"
        );
        ensure!(
            draw(cx)?.as_deref() == Some("🐈東京"),
            "Find searched a draft"
        );
        insert(ns_string!("日本"));
        // SAFETY: GPUI returns the selected range by value as NSRange.
        let caret: NSRange = unsafe { msg_send![view, selectedRange] };
        ensure!(caret == NSRange::new(4, 0), "Invalid caret {caret:?}");
        ensure!(draw(cx)?.as_deref() == Some("🐈日本"));
        let escape = key_down(number, Flags::empty(), ns_string!("\u{1b}"), 0x35, false)?;
        view.keyDown(&escape);
        ensure!(draw(cx)?.is_none(), "Find did not close");
        let inputs = cx.update(|cx| driver.drain(pane, cx))?;
        ensure!(
            !inputs
                .iter()
                .any(|input| matches!(input, scene::Input::UserBytes(_) | scene::Input::Intent(_))),
            "Find wrote to the shell"
        );
        println!("AppKit committed the marked replacement once and kept text out of the shell");
        Ok(())
    }

    fn option_sides(
        cx: &mut VisualTestAppContext,
        window: AnyWindowHandle,
        driver: &scene::Driver,
        view: &NSView,
        number: isize,
    ) -> Result<()> {
        const LEFT_OPTION: usize = 0x20;
        const RIGHT_OPTION: usize = 0x40;

        let layout = cx.update(|cx| cx.keyboard_layout().id().to_owned());
        let (base, code, alt, text) = match layout.as_str() {
            "com.apple.keylayout.US" | "com.apple.keylayout.ABC" => {
                (ns_string!("b"), 0x0b, b"\x1bb".as_slice(), "∫".as_bytes())
            }
            "com.apple.keylayout.German" => {
                (ns_string!("5"), 0x17, b"\x1b5".as_slice(), b"[".as_slice())
            }
            "com.apple.keylayout.British" => {
                (ns_string!("3"), 0x14, b"\x1b3".as_slice(), b"#".as_slice())
            }
            _ => {
                println!("AppKit Option side fixture has no test chord for {layout}");
                return Ok(());
            }
        };
        let pane = cx
            .update_window(window, |_, w, cx| driver.state(w, cx).focus)?
            .context("Fixture terminal needs focus")?;
        let host = Engine::try_new(scene::GridSize::INITIAL, CellSize::default())?;
        let automatic = match layout.as_str() {
            "com.apple.keylayout.US" | "com.apple.keylayout.ABC" => alt,
            _ => text,
        };
        let arrow = (Flags::Function | Flags::NumericPad).bits();
        for (mask, key, code, expected) in [
            (0, base, code, automatic),
            (LEFT_OPTION, base, code, alt),
            (RIGHT_OPTION, base, code, text),
            (LEFT_OPTION | RIGHT_OPTION, base, code, alt),
            (arrow, ns_string!("\u{f702}"), 0x7b, b"\x1bb"),
            (arrow, ns_string!("\u{f703}"), 0x7c, b"\x1bf"),
        ] {
            let flags = Flags::Option | Flags::from_bits_retain(mask);
            let event = key_down(number, flags, key, code, false)?;
            view.keyDown(&event);
            cx.run_until_parked();

            let inputs = cx.update(|cx| driver.drain(pane, cx))?;
            let received = inputs.len();
            let mut bytes = Vec::new();
            for input in inputs {
                if let scene::Input::Intent(view) = input {
                    bytes.extend(host.admit(view.intent)?.context("Terminal key bytes")?);
                }
            }
            ensure!(
                bytes == expected,
                "Option mask {mask:#x} key {code:#x} on {layout} sent {bytes:02x?} from {received} inputs"
            );
            println!("AppKit Option mask {mask:#x} key {code:#x} on {layout} sent {bytes:02x?}");
        }

        Ok(())
    }

    fn key_down(
        number: isize,
        flags: Flags,
        characters: &NSString,
        code: u16,
        repeat: bool,
    ) -> Result<Retained<NSEvent>> {
        NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, NSPoint::default(), flags, 1., number, None,
            characters, characters, repeat, code,
        ).context("Synthetic key event")
    }
}

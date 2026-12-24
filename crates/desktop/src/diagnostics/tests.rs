#[cfg(debug_assertions)]
mod socket;

use super::Report;
use crate::scene::{self, Builtin, Workspace};
use crate::session::Event;
use gpui::{KeyUpEvent, Keystroke, TestAppContext, VisualTestContext, WindowHandle, px, size};
use kade_protocol::api::window::SplitDirection;

fn open(source: &mut VisualTestContext) {
    source.simulate_keystrokes(scene::PALETTE_KEY);
    source.simulate_keystrokes("d i a g n o s t i c s enter");
}

fn draw(view: &mut VisualTestContext) {
    view.update(|w, cx| w.draw(cx).clear(cx));
}

#[cfg(debug_assertions)]
fn click(view: &mut VisualTestContext, selector: &'static str) {
    draw(view);
    let center = view.debug_bounds(selector).expect(selector).center();
    view.simulate_click(center, gpui::Modifiers::none());
}

fn check_narrow(diagnostics: &mut VisualTestContext) {
    diagnostics.simulate_resize(size(px(300.), px(320.)));
    draw(diagnostics);
    let controls = diagnostics.update(|w, _| {
        w.debug_a11y_tree_json()
            .expect("diagnostics accessibility tree")
    });
    for label in ["Connection", "Sync", "Graphics", "Copy redacted report"] {
        assert!(controls.contains(label), "Missing {label} at narrow width");
    }
}

#[gpui::test]
fn diagnostics_tracks_the_workspace_through_disconnect_and_reconnect(cx: &mut TestAppContext) {
    cx.update(scene::prepare);
    let root: WindowHandle<Workspace> = cx.open_window(size(px(1100.), px(750.)), scene::new);
    let app = cx.update(|cx| root.read(cx).expect("workspace window").active(cx));
    let mut source = VisualTestContext::from_window(root.into(), cx);

    open(&mut source);
    let handle = cx.update(|cx| app.read(cx).diagnostics.window.expect("diagnostics window"));
    let mut diagnostics = VisualTestContext::from_window(handle.into(), cx);
    diagnostics.simulate_accessibility_activation();

    let copy = |view: &mut VisualTestContext| {
        draw(view);
        view.simulate_keystrokes("enter");
        view.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse("enter").expect("Enter key"),
        });
        view.update(|_, cx| {
            app.read(cx)
                .workspace
                .view()
                .read_clipboard(cx)
                .and_then(|item| item.text())
                .expect("copied diagnostics report")
        })
    };

    let online = copy(&mut diagnostics);
    assert!(online.contains("Host status: Online"), "{online}");
    assert!(online.contains("Connection path: Local socket"), "{online}");
    assert!(online.contains("Workspace view: Current"), "{online}");
    assert!(online.contains("Tabs with pending edits: 0"), "{online}");
    assert!(
        online.contains("Software emulation: Not reported"),
        "{online}"
    );

    check_narrow(&mut diagnostics);

    source.simulate_scale_factor_change(2.);
    let scaled = copy(&mut diagnostics);
    assert!(scaled.contains("Display scale: 2×"), "{scaled}");

    source.update(|w, cx| {
        app.update(cx, |app, cx| {
            app.run(&Builtin::Split(SplitDirection::Right).into(), w, cx);
        });
    });
    diagnostics.run_until_parked();
    let pending = copy(&mut diagnostics);
    assert!(pending.contains("Tabs with pending edits: 1"), "{pending}");

    source.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.workspace
                .record_host_name("private-host-title".into(), cx);
            app.update_event(Event::CatalogUnavailable, cx);
            cx.notify();
        });
    });
    diagnostics.run_until_parked();
    let offline = copy(&mut diagnostics);
    assert!(offline.contains("Host status: Unavailable"), "{offline}");
    assert!(offline.contains("Workspace view: Cached view"), "{offline}");
    assert!(!offline.contains("private-host-title"), "{offline}");

    source.update(|_, cx| {
        app.update(cx, |app, cx| {
            scene::connect(app, cx);
            cx.notify();
        });
    });
    diagnostics.run_until_parked();
    let reconnected = copy(&mut diagnostics);
    assert!(reconnected.contains("Host status: Online"), "{reconnected}");
    assert!(
        reconnected.contains("Workspace view: Current"),
        "{reconnected}"
    );

    open(&mut source);
    assert_eq!(
        cx.update(|cx| app.read(cx).diagnostics.window),
        Some(handle),
        "opening diagnostics twice should reuse the window",
    );
    draw(&mut diagnostics);
    diagnostics.simulate_keystrokes("escape");
    assert!(
        cx.update(|cx| handle.read(cx).is_err()),
        "Escape should close diagnostics",
    );

    open(&mut source);
    let reopened: WindowHandle<Report> = cx.update(|cx| {
        app.read(cx)
            .diagnostics
            .window
            .expect("reopened diagnostics")
    });
    assert_ne!(reopened, handle, "Opening again should create a new window");
}

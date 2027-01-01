//! Resize and operate the compact tab selector and pane rail.

use super::{Builtin, HostEvent, REFRESH, Workspace};
use crate::actions::Page;
use gpui::{Modifiers, TestAppContext, point, px, size};

#[gpui::test(iterations = 3)]
fn compact_rail_uses_every_available_pane_slot_during_resize(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.split();
    let focused = desk.state().focus;

    for (width, count) in [
        (164., 2),
        (163., 1),
        (160., 1),
        (159., 0),
        (160., 1),
        (164., 2),
    ] {
        desk.cx.simulate_resize(size(px(width), px(780.)));
        for _ in 0..2 {
            desk.refresh(REFRESH);
            let add = desk.bounds("compact-new-pane");
            assert_eq!(add.size.width, px(44.));
            assert!(add.right() <= px(width - 8.));
            assert_eq!(desk.state().focus, focused);

            let mut right = add.left() - px(8.);
            for (name, shown, size) in [
                ("compact-more", count < 2, 44.),
                ("compact-pane-2", count > 0, 48.),
                ("compact-pane-1", count == 2, 48.),
            ] {
                let bounds = desk.cx.debug_bounds(name);
                assert_eq!(bounds.is_some(), shown, "{name} at {width}");
                if let Some(button) = bounds {
                    assert_eq!(button.right(), right, "{name} at {width}");
                    assert_eq!(button.size.width, px(size), "{name} at {width}");
                    right = button.left();
                }
            }

            assert!(right >= px(8.), "clipped at {width}");
        }
    }
}

fn click(desk: &mut Workspace, name: &'static str) {
    let button = desk.bounds(name).center();
    desk.cx.simulate_click(button, Modifiers::none());
    desk.refresh(REFRESH);
}

#[gpui::test(iterations = 3)]
fn compact_buttons_focus_choose_and_add_exactly_one_pane(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    for _ in 1..6 {
        desk.split();
    }
    desk.cx.simulate_resize(size(px(348.), px(720.)));
    desk.refresh(REFRESH);
    assert_eq!(desk.state().focus.unwrap(), crate::test_pane(6));

    click(&mut desk, "compact-pane-5");
    let fifth = desk.state().focus.unwrap();
    assert_eq!(fifth.get(), 5);

    click(&mut desk, "compact-more");
    desk.cx.update(|_, cx| {
        let palette = desk
            .driver
            .desktop
            .read(cx)
            .overlay
            .palette
            .as_ref()
            .expect("More opens a picker");
        assert!(matches!(palette.page, Page::Panes { .. }));
    });
    assert_eq!(desk.state().focus, Some(fifth));
    desk.cx.simulate_keystrokes("escape");
    desk.refresh(REFRESH);

    let left = desk.bounds("compact-pane-5").left();
    let add = desk.bounds("compact-new-pane").left();
    click(&mut desk, "compact-new-pane");
    let seventh = desk.state().focus.unwrap();
    assert_eq!(seventh.get(), 7);
    assert_eq!(desk.bounds("compact-pane-5").left(), left - px(24.));
    assert_eq!(desk.bounds("compact-new-pane").left(), add + px(24.));

    desk.reply(seventh, HostEvent::Ready);
    desk.refresh(REFRESH);
    assert_eq!(desk.bounds("compact-new-pane").left(), add + px(24.));
    assert_eq!(desk.state().focus, Some(seventh));
    assert_eq!(desk.state().tabs, 1);
    desk.bounds("compact-pane-7");
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.layout().ordered_panes().len(), 7);
        assert!(app.overlay.palette.is_none());
    });
}

fn swipe(desk: &mut Workspace, dx: f32, dy: f32) {
    let center = desk.bounds("tab-selector").center();
    let half = point(px(dx / 2.), px(dy / 2.));
    let active = desk.state().tab;
    let held = |desk: &mut Workspace| {
        assert_eq!(desk.state().tab, active, "switched before release");
        desk.cx.update(|_, cx| {
            assert!(
                desk.driver.desktop.read(cx).overlay.palette.is_none(),
                "picker opened before release"
            );
        });
    };

    desk.grab(center - half);
    held(desk);
    desk.drag_to(center + half, Modifiers::none());
    held(desk);
    desk.release(center + half, Modifiers::none());
}

#[gpui::test(iterations = 3)]
fn compact_tab_selector_distinguishes_taps_diagonals_and_horizontal_swipes(
    cx: &mut TestAppContext,
) {
    let mut desk = Workspace::open(cx);
    let first = desk.state().tab;
    desk.act(Builtin::NewTab);
    let second = desk.state();
    desk.reply(second.focus.unwrap(), HostEvent::Ready);
    desk.cx.simulate_resize(size(px(650.), px(720.)));
    desk.refresh(REFRESH);

    for dx in [0., 39.] {
        swipe(&mut desk, dx, 0.);
        desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            let palette = app
                .overlay
                .palette
                .as_ref()
                .expect("short tap opens the tab picker");
            assert!(matches!(palette.page, Page::Tabs { .. }));
        });
        desk.cx.simulate_keystrokes("escape");
        desk.refresh(REFRESH);
        assert_eq!(desk.state().tab, second.tab);
    }

    for (dx, dy, expected) in [
        (40., 27., second.tab),
        (40., 0., first),
        (-40., 0., second.tab),
    ] {
        swipe(&mut desk, dx, dy);
        assert_eq!(desk.state().tab, expected, "swipe ({dx}, {dy})");
        desk.cx.update(|_, cx| {
            assert!(desk.driver.desktop.read(cx).overlay.palette.is_none());
        });
    }
}

#[gpui::test]
fn closing_the_last_pane_clears_the_compact_grid_and_reopen_rejects_old_focus(
    cx: &mut TestAppContext,
) {
    let mut desk = Workspace::open(cx);
    desk.cx.simulate_resize(size(px(400.), px(720.)));
    desk.refresh(REFRESH);
    let closed = desk.state().focus.unwrap();
    desk.act(Builtin::ZoomOrRestorePane);
    desk.cx.update(|_, cx| {
        desk.driver
            .desktop
            .update(cx, |app, cx| app.prune_pane(closed, cx));
        desk.driver.confirm_layout(cx).expect("empty scene catalog");
    });
    desk.refresh(REFRESH);

    let empty = desk.state();
    assert_eq!(empty.focus, None);
    assert!(empty.panes.is_empty());
    assert!(!empty.zoomed);

    desk.act(Builtin::NewTerminal);
    let reopened = desk.state().focus.expect("replacement terminal");
    assert_ne!(reopened, closed);
    desk.cx.update(|_, cx| {
        desk.driver
            .desktop
            .update(cx, |app, cx| app.focus_id(closed, cx));
    });
    assert_eq!(desk.state().focus, Some(reopened));
}

#[gpui::test]
fn overview_selection_works_the_same_at_phone_and_desktop_widths(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.split();
    let focused = desk.state().focus;
    for width in [402., 1300.] {
        desk.cx.simulate_resize(size(px(width), px(780.)));
        desk.act(Builtin::TabOverview);
        let card = desk.bounds("overview-tab-0").center();
        assert!(desk.cx.debug_bounds("overview-mark-0").is_none());
        desk.grab(card);
        desk.refresh(gpui::GestureTuning::default().long_press_duration);
        desk.release(card, Modifiers::none());
        desk.bounds("overview-mark-0");
        desk.cx.simulate_click(card, Modifiers::none());
        desk.refresh(REFRESH);
        assert!(desk.cx.debug_bounds("overview-mark-0").is_none());
        assert!(desk.state().overview);
        desk.cx.simulate_click(card, Modifiers::none());
        desk.refresh(REFRESH);
        assert!(!desk.state().overview);
        assert_eq!(desk.state().focus, focused);
        desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            assert_eq!(app.workspace.layout().ordered_panes().len(), 2);
        });
    }
}

//! An idle terminal should not redraw an animation hidden in another pane or tab.

use super::{Builtin, HostEvent, REFRESH, TerminalEvent, Workspace};
use crate::blocks::preview::FileView;
use gpui::{Modifiers, TestAppContext};
use kade_preview::navigation::Selection;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

fn animated_preview(desk: &mut Workspace) {
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let paths = Arc::from([Arc::from("/loop.gif")]);
            app.previews.preview = Selection::open(paths, 0, |_| FileView::looping_gif(cx));
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
}

#[track_caller]
fn check_wake(desk: &mut Workspace, expected: bool) {
    desk.refresh(Duration::from_millis(25));

    let woke = Rc::new(Cell::new(false));
    let flag = Rc::clone(&woke);
    let _watch = desk
        .cx
        .update(|_, cx| cx.observe(&desk.driver.desktop, move |_, _| flag.set(true)));
    desk.cx.advance_clock(Duration::from_millis(45));
    desk.cx.run_until_parked();
    assert_eq!(woke.get(), expected, "unexpected desktop wake");
    desk.refresh(Duration::ZERO);
}

#[gpui::test]
fn only_visible_file_surfaces_schedule_animation(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let shell = desk.state().focus.expect("shell");
    desk.reply(
        shell,
        HostEvent::Terminal(TerminalEvent::Output(b"\x1b[?25l".to_vec())),
    );
    animated_preview(&mut desk);
    check_wake(&mut desk, true);

    let button = desk.bounds("open-preview-pane");
    desk.cx.simulate_click(button.center(), Modifiers::none());
    desk.refresh(REFRESH);
    desk.act(Builtin::NextPane);
    assert_eq!(desk.state().focus, Some(shell));
    check_wake(&mut desk, true);

    desk.act(Builtin::ZoomOrRestorePane);
    assert!(
        desk.cx.debug_bounds("file-tile-2").is_none(),
        "file is still visible"
    );
    check_wake(&mut desk, false);
    desk.act(Builtin::ZoomOrRestorePane);
    check_wake(&mut desk, true);

    desk.act(Builtin::NewTab);
    let second = desk.state().focus.expect("second shell");
    desk.reply(second, HostEvent::Ready);
    desk.reply(
        second,
        HostEvent::Terminal(TerminalEvent::Output(b"\x1b[?25l".to_vec())),
    );
    check_wake(&mut desk, false);
    desk.act(Builtin::PreviousTab);
    check_wake(&mut desk, true);
}

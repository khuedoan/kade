//! Check the rendered dialog without opening a host connection or reading native files.

use super::{HostEvent, REFRESH, State, TerminalEvent, Workspace, accessible_labels, scene};
use crate::blocks::preview::FileView;
use crate::components::feedback::Feedback;
use gpui::{TestAppContext, px, size};
use kade_preview::navigation::{Selection, Step};
use kade_protocol::terminal::KeyAction;
use std::sync::Arc;
use std::time::Duration;

#[gpui::test]
fn preview_keeps_the_original_terminal(cx: &mut TestAppContext) {
    check_preview(&mut Workspace::open(cx), 1300.);
}

#[gpui::test]
fn preview_keeps_both_sides_of_a_split(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.split();
    check_preview(&mut desk, 1300.);
}

#[gpui::test]
fn preview_keeps_the_compact_terminal(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.cx.simulate_resize(size(px(360.), px(780.)));
    desk.refresh(REFRESH);
    check_preview(&mut desk, 360.);
}

fn check_preview(desk: &mut Workspace, width: f32) {
    desk.cx.simulate_accessibility_activation();
    let before = desk.state();
    let source = before.focus.expect("terminal");
    let identity = desk.cx.update(|_, cx| {
        for tile in &before.panes {
            drop(desk.driver.drain(tile.id, cx).expect("terminal input"));
        }
        let app = desk.driver.desktop.read(cx);
        let pane = &app.workspace.panes()[&source];
        (pane.resource.clone(), pane.claim_key)
    });

    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let paths = Arc::from([Arc::from("/one.txt"), Arc::from("/two.txt")]);
            app.previews.preview =
                Selection::open(paths, 0, |path| FileView::sample(&path, b"one", cx));
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
    check_terminal(desk, &before);
    let labels = accessible_labels(desk, false);
    assert!(
        labels.iter().any(|label| label == "File preview"),
        "{labels:?}"
    );
    assert!(labels.iter().any(|label| label == "one"), "{labels:?}");

    let output = TerminalEvent::Output(b"live-output".to_vec());
    desk.reply(source, HostEvent::Terminal(output));
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let first = app.previews.preview.as_mut().expect("first file");
            assert!(
                first.step(Step::Next, |path| FileView::sample(&path, b"two", cx)),
                "preview did not select the second file"
            );
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
    check_terminal(desk, &before);
    let labels = accessible_labels(desk, false);
    assert!(labels.iter().any(|label| label == "two"), "{labels:?}");
    assert!(!labels.iter().any(|label| label == "one"), "{labels:?}");
    desk.cx.update(|_, cx| {
        let screen = desk.driver.screen(source, cx).expect("source screen");
        assert!(
            screen.grid_text().contains("live-output"),
            "output froze behind the preview"
        );
    });

    desk.cx.simulate_resize(size(px(width), px(600.)));
    desk.refresh(REFRESH);
    let resized = desk.state();
    for tile in &resized.panes {
        assert_eq!(desk.take_resize(tile.id), tile.grid, "wrong terminal grid");
    }

    desk.cx.simulate_keystrokes("a down escape");
    desk.refresh(REFRESH);
    check_terminal(desk, &resized);
    let labels = accessible_labels(desk, false);
    assert!(
        !labels.iter().any(|label| label == "File preview"),
        "{labels:?}"
    );
    desk.cx.simulate_keystrokes("j");
    desk.refresh(REFRESH);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        let pane = &app.workspace.panes()[&source];
        assert_eq!(
            (&pane.resource, pane.claim_key),
            (&identity.0, identity.1),
            "replaced shell"
        );
        let sent = desk.driver.drain(source, cx).expect("terminal input");
        assert!(
            sent.iter().any(
                |event| event.key_event().is_some_and(
                    |key| key.text.as_deref() == Some("j") && key.action == KeyAction::Press
                )
            ),
            "input did not return to the shell"
        );
    });
}

fn check_terminal(desk: &mut Workspace, before: &State) {
    use scene::Input;

    let now = desk.state();
    assert_eq!(now.tab, before.tab, "preview switched tabs");
    assert_eq!(now.focus, before.focus, "preview moved focus");
    assert_eq!(
        now.panes.len(),
        before.panes.len(),
        "preview changed the pane count"
    );
    for (current, old) in now.panes.iter().zip(&before.panes) {
        assert_eq!(current.id, old.id, "preview replaced a terminal");
        assert_eq!(current.tile, old.tile, "preview moved a divider");
        assert_eq!(current.terminal, old.terminal, "preview moved the terminal");
        assert_eq!(current.grid, old.grid, "preview resized the terminal");
        assert_eq!(
            current.frame_grid, old.frame_grid,
            "preview changed the displayed grid"
        );
        assert!(current.live, "terminal disconnected");
        let sent = desk
            .cx
            .update(|_, cx| desk.driver.drain(current.id, cx).expect("terminal input"));
        for event in sent {
            assert!(
                !matches!(
                    event,
                    Input::Fit(_) | Input::UserBytes(_) | Input::Bytes(_) | Input::Intent(_)
                ),
                "the preview sent input to a terminal"
            );
        }
    }
}

#[gpui::test]
fn a_new_document_starts_at_the_top(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let text = "a long document\n".repeat(150);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let paths = Arc::from([Arc::from("/one.txt"), Arc::from("/two.txt")]);
            app.previews.preview = Selection::open(paths, 0, |path| {
                FileView::sample(&path, text.as_bytes(), cx)
            });
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
    let offset = |desk: &mut Workspace| {
        desk.cx.update(|_, cx| {
            desk.driver
                .desktop
                .read(cx)
                .previews
                .preview
                .as_ref()
                .expect("current preview")
                .view
                .scroll_offset(cx)
        })
    };
    let top = offset(&mut desk);
    desk.cx.simulate_keystrokes("down");
    desk.refresh(REFRESH);
    let first_line = offset(&mut desk);
    assert!(first_line < top, "down did not scroll the document");
    desk.cx.simulate_keystrokes("pagedown");
    desk.refresh(REFRESH);
    let page = offset(&mut desk);
    assert!(page < first_line, "page down did not scroll further");

    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let selected = app.previews.preview.as_mut().expect("first file");
            assert!(selected.step(Step::Next, |path| {
                FileView::sample(&path, text.as_bytes(), cx)
            }));
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
    assert_eq!(
        offset(&mut desk),
        top,
        "inherited a different document's scroll offset"
    );
}

fn pending_download(desk: &mut Workspace, name: &str) -> async_channel::Sender<u8> {
    let (hold, waiting) = async_channel::bounded(1);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.feedback.track_download(
                name.into(),
                move |_, progress| {
                    hold.try_send(progress.clone()).expect("one download");
                    Ok(())
                },
                Feedback::saved,
                cx,
            );
        });
    });
    desk.refresh(REFRESH);
    waiting.try_recv().expect("download started")
}

#[gpui::test]
fn cancel_only_the_visible_download(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.cx.simulate_accessibility_activation();
    let first = pending_download(&mut desk, "notes");
    let second = pending_download(&mut desk, "project");
    first.try_send(52).unwrap();
    second.try_send(18).unwrap();
    desk.refresh(REFRESH);
    let labels = accessible_labels(&mut desk, false);
    assert!(
        labels.iter().any(|s| s.contains("project · 18%")),
        "{labels:?}"
    );

    let cancel = desk.bounds("cancel-download");
    desk.cx
        .simulate_click(cancel.center(), gpui::Modifiers::none());
    desk.refresh(REFRESH);
    assert!(second.is_closed());
    assert!(!first.is_closed());
    let labels = accessible_labels(&mut desk, false);
    assert!(
        labels.iter().any(|s| s.contains("notes · 52%")),
        "{labels:?}"
    );

    desk.cx.simulate_keystrokes("escape");
    desk.refresh(REFRESH);
    assert!(first.is_closed());
    assert!(desk.cx.debug_bounds("cancel-download").is_none());
}

#[gpui::test]
fn finishing_an_older_download_keeps_the_latest_progress(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let first = pending_download(&mut desk, "one");
    let second = pending_download(&mut desk, "two");
    drop(first);
    desk.refresh(REFRESH);
    assert!(desk.cx.debug_bounds("cancel-download").is_some());
    drop(second);
    desk.refresh(REFRESH);
    assert!(desk.cx.debug_bounds("cancel-download").is_none());
}

#[gpui::test]
fn completed_download_is_draggable_until_the_notice_expires(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    drop(pending_download(&mut desk, "project"));
    desk.refresh(REFRESH);
    let start = desk.bounds("saved-download").center();
    desk.grab(start);
    let end = gpui::point(start.x - px(18.), start.y);
    desk.drag_to(end, gpui::Modifiers::none());
    assert!(desk.cx.update(|_, cx| cx.has_active_drag()));
    desk.release(end, gpui::Modifiers::none());
    desk.refresh(Duration::from_secs(6));
    assert!(desk.cx.debug_bounds("saved-download").is_none());
}

#[gpui::test]
fn a_saved_file_drop_quotes_the_path_for_the_terminal_under_the_pointer(cx: &mut TestAppContext) {
    use kade_protocol::terminal::Intent;
    use scene::Input;
    let mut desk = Workspace::open(cx);
    let id = desk.state().focus.expect("live terminal");
    let name = "/tmp/project notes";
    drop(pending_download(&mut desk, name));
    desk.refresh(REFRESH);
    desk.cx
        .update(|_, cx| drop(desk.driver.drain(id, cx).unwrap()));
    let start = desk.bounds("saved-download").center();
    let end = desk.bounds("terminal-tile-1").center();
    desk.grab(start);
    desk.drag_to(end, gpui::Modifiers::none());
    desk.release(end, gpui::Modifiers::none());
    desk.refresh(REFRESH);
    let events = desk.cx.update(|_, cx| desk.driver.drain(id, cx).unwrap());
    let quoted = kade_terminal::Emulator::quote_file_paths(&[name.to_owned()]).unwrap();
    let writes = events
        .into_iter()
        .filter_map(|input| match input {
            Input::Intent(view) => Some(view.intent),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(matches!(writes.as_slice(),[Intent::Paste {text, approved:None}] if *text == quoted));
}

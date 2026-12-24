//! Use the real preview controls and GPUI input with in-memory documents.

use super::{Builtin, HostEvent, REFRESH, TerminalEvent, Workspace, accessible_labels, scene};
use crate::actions::Command;
use crate::blocks::preview::{FileView, Target};
use gpui::{
    Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase, point, px, size,
};
use kade_client::PaneId;
use kade_preview::navigation::Selection;
use kade_protocol::terminal::KeyAction;
use std::sync::Arc;

fn show_preview(desk: &mut Workspace) {
    show_path(desk, "/report.txt");
}

fn show_path(desk: &mut Workspace, path: &str) {
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let paths = Arc::from([Arc::from(path)]);
            app.previews.preview = Selection::open(paths, 0, |path| {
                FileView::sample(&path, "lines of text\n".repeat(180).as_bytes(), cx)
            });
            cx.notify();
        });
    });
    desk.refresh(REFRESH);
}

pub(super) fn open_file(desk: &mut Workspace) -> PaneId {
    show_preview(desk);
    promote_preview(desk)
}

fn promote_preview(desk: &mut Workspace) -> PaneId {
    let button = desk.bounds("open-preview-pane");
    desk.cx.simulate_click(button.center(), Modifiers::none());
    desk.refresh(REFRESH);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.previews.preview.is_none(), "preview stayed open");
        let Some(Target::File(id)) = app.workspace.pane_target() else {
            panic!("the new file did not take focus")
        };
        assert!(
            !app.workspace.panes().contains_key(&id),
            "allocated a terminal for a file"
        );
        id
    })
}

fn file_offset(desk: &mut Workspace, id: PaneId) -> gpui::Pixels {
    desk.cx.update(|_, cx| {
        desk.driver
            .desktop
            .read(cx)
            .workspace
            .file_panes()
            .get(id)
            .expect("open file")
            .selected()
            .view
            .scroll_offset(cx)
    })
}

#[gpui::test(iterations = 3)]
fn the_file_under_the_pointer_scrolls_without_claiming_terminal_focus(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let shell = desk.state().focus.expect("initial terminal");
    let file = open_file(&mut desk);
    desk.act(Builtin::NextPane);
    assert_eq!(desk.state().focus, Some(shell));

    let body = desk.bounds("file-body-2");
    let position = body.center();
    let grid = desk.state().panes[0].grid;
    desk.cx
        .simulate_mouse_move(position, None, Modifiers::none());

    let wheel = ScrollDelta::Lines(point(0., -3.));
    let pixels = |dy| ScrollDelta::Pixels(point(px(0.), px(dy)));
    let mut offset = file_offset(&mut desk, file);
    for (source, phase, delta) in [
        (ScrollSource::Pointer, TouchPhase::Moved, wheel),
        (ScrollSource::Pointer, TouchPhase::Moved, pixels(-12.5)),
        (ScrollSource::Touch, TouchPhase::Started, pixels(-8.)),
        (ScrollSource::Touch, TouchPhase::Moved, pixels(-15.)),
    ] {
        desk.cx.simulate_event(ScrollEvent {
            position,
            delta,
            source,
            touch_phase: phase,
            ..ScrollEvent::default()
        });
        desk.refresh(REFRESH);

        let next = file_offset(&mut desk, file);
        assert!(next < offset, "{source:?} {phase:?} did not move the file");
        offset = next;
        assert_eq!(desk.state().focus, Some(shell));
        assert_eq!(desk.state().panes[0].grid, grid);
        assert_eq!(desk.bounds("file-body-2"), body);
    }

    desk.cx.simulate_event(ScrollEvent {
        position,
        delta: pixels(9.),
        source: ScrollSource::Touch,
        touch_phase: TouchPhase::Moved,
        ..ScrollEvent::default()
    });
    desk.refresh(REFRESH);
    let reversed = file_offset(&mut desk, file);
    assert!(reversed > offset, "touch reversal lost");

    desk.cx.simulate_event(ScrollEvent {
        position,
        source: ScrollSource::Touch,
        touch_phase: TouchPhase::Ended,
        delta: pixels(0.),
        ..ScrollEvent::default()
    });
    desk.refresh(REFRESH);
    assert_eq!(file_offset(&mut desk, file), reversed);
    assert_eq!(desk.state().focus, Some(shell));
}

#[gpui::test]
fn a_file_header_obeys_the_workspace_hover_setting_without_reflow(cx: &mut TestAppContext) {
    for reveal in [false, true] {
        let config = format!(
            "return {{ workspace = {{ pane_headers = false, reveal_header_on_hover = {reveal} }} }}"
        );
        let mut desk = Workspace::with_settings(cx, &config);
        open_file(&mut desk);
        let tile = desk.bounds("file-tile-2");
        let terminal = desk.bounds("terminal-tile-1");

        desk.cx
            .simulate_mouse_move(terminal.center(), None, Modifiers::none());
        desk.refresh(REFRESH);
        assert!(desk.cx.debug_bounds("pane-header-2").is_none());
        let before = desk.bounds("file-body-2");
        let shell = desk.state().panes[0].grid;

        let header_point = point(tile.center().x, tile.top() + px(12.));
        for target in [
            tile.center(),
            header_point,
            tile.center(),
            terminal.center(),
        ] {
            desk.cx.simulate_mouse_move(target, None, Modifiers::none());
            desk.refresh(REFRESH);
            let active = reveal && tile.contains(&target);
            assert_eq!(desk.cx.debug_bounds("pane-header-2").is_some(), active);
            assert_eq!(desk.bounds("file-body-2"), before);
            assert_eq!(desk.state().panes[0].grid, shell);
        }
    }
}

#[gpui::test]
fn the_pane_picker_distinguishes_equal_filenames_by_directory(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    show_path(&mut desk, "/first/report.txt");
    let first = promote_preview(&mut desk);
    desk.act(Builtin::NextPane);

    show_path(&mut desk, "/second/report.txt");
    let second = promote_preview(&mut desk);
    assert_ne!(first, second);
    for (query, expected) in [("f i r s t enter", first), ("s e c o n d enter", second)] {
        desk.act(Builtin::FindPane);
        desk.cx.simulate_keystrokes(query);
        desk.refresh(REFRESH);
        desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            assert_eq!(app.workspace.pane_target(), Some(Target::File(expected)));
        });
    }
}

#[gpui::test]
fn pane_drag_handles_do_not_advertise_a_click_action(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.cx.simulate_accessibility_activation();
    desk.split();
    open_file(&mut desk);

    let tree = super::accessible_nodes(&mut desk, true);
    let nodes = tree["nodes"].as_object().expect("accessible workspace");
    let mut titles = Vec::new();
    for node in nodes.values() {
        let aria = &node["aria"];
        let Some(label) = aria["label"]
            .as_str()
            .and_then(|name| name.strip_prefix("Drag pane "))
        else {
            continue;
        };
        assert_eq!(aria["role"], "Group", "{label} is a pointer-only handle");

        assert_ne!(label, "to another pane or tab");
        titles.push(label);
    }

    assert!(
        titles.contains(&"report.txt"),
        "missing file title: {titles:?}"
    );
    assert!(titles.len() > 1, "missing terminal title: {titles:?}");
}

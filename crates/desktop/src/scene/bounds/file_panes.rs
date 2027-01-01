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
            .file_block(id)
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

#[gpui::test]
fn file_pane_routes_keys_and_releases_the_same_terminal(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.cx.simulate_accessibility_activation();
    let start = desk.state();
    let shell = start.focus.expect("shell");
    desk.reply(
        shell,
        HostEvent::Terminal(TerminalEvent::Output(b"\x1b[?1004h".to_vec())),
    );
    desk.refresh(REFRESH);
    let id = open_file(&mut desk);
    let visible = desk.state();
    assert_eq!(visible.panes.len(), 1);
    assert!(visible.panes[0].tile.width() < start.panes[0].tile.width());
    let labels = accessible_labels(&mut desk, false);
    assert!(labels.iter().any(|label| label == "File pane report.txt"));
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(!app.accepts_composition(shell));
        assert_eq!(
            app.workspace.reported_focus(),
            None,
            "terminal claimed file focus"
        );
        assert_eq!(app.workspace.layout().pane_ids(), [shell, id].into());
    });

    desk.cx.update(|window, cx| {
        desk.driver.mark_text(shell, "composition", window, cx);
        desk.driver.desktop.update(cx, |app, cx| {
            assert!(app.input.composition(shell).is_none());
            app.commit_terminal_text("commit", cx);
            assert!(
                !app.workspace
                    .send_text_bytes(&app.settings, b"paste".to_vec(), cx)
            );
        });
    });
    desk.cx.simulate_keystrokes("s down enter");
    desk.refresh(REFRESH);
    assert!(file_offset(&mut desk, id) < px(0.));
    desk.cx.update(|_, cx| {
        for event in desk.driver.drain(shell, cx).expect("shell input") {
            assert!(
                !matches!(
                    event,
                    scene::Input::UserBytes(_) | scene::Input::Bytes(_) | scene::Input::Intent(_)
                ),
                "file keys reached the shell"
            );
        }
    });

    desk.act(Builtin::ZoomOrRestorePane);
    assert!(desk.state().zoomed);
    assert!(
        desk.state().panes.is_empty(),
        "terminal painted under the zoomed file"
    );
    desk.act(Builtin::ZoomOrRestorePane);
    assert_eq!(desk.state().panes[0].tile, visible.panes[0].tile);
    desk.act(Builtin::ClosePane);
    let restored = desk.state();
    assert_eq!(restored.focus, Some(shell));
    assert_eq!(restored.panes[0].grid, start.panes[0].grid);
    desk.cx.simulate_keystrokes("k");
    desk.cx.update(|_, cx| {
        let sent = desk.driver.drain(shell, cx).expect("shell input");
        assert!(sent.iter().any(|event| {
            event.key_event().is_some_and(|key| {
                key.text.as_deref() == Some("k") && key.action == KeyAction::Press
            })
        }));
    });
}

#[gpui::test]
fn a_file_survives_tab_switches_and_terminal_exit(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let shell = desk.state().focus.expect("shell");
    let id = open_file(&mut desk);
    desk.cx.simulate_keystrokes("pagedown");
    desk.refresh(REFRESH);
    let offset = file_offset(&mut desk, id);
    assert!(offset < px(0.));
    desk.act(Builtin::NextPane);
    assert_eq!(desk.state().focus, Some(shell));
    desk.act(Builtin::NextPane);
    assert!(
        desk.state().focus.is_none(),
        "document focus reported as a terminal"
    );
    desk.act(Builtin::NewTab);
    let other = desk.state().focus.expect("new shell");
    assert_ne!(other, shell);
    desk.act(Builtin::PreviousTab);
    assert_eq!(file_offset(&mut desk, id), offset);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert_eq!(app.workspace.pane_target(), Some(Target::File(id)));
            app.prune_pane(shell, cx);
            assert_eq!(app.workspace.pane_target(), Some(Target::File(id)));
            assert_eq!(app.workspace.layout().ordered_panes(), [id]);
        });
    });
    desk.refresh(REFRESH);
    assert_eq!(file_offset(&mut desk, id), offset);
    let menu = desk.bounds("pane-menu-2");
    desk.cx.simulate_click(menu.center(), Modifiers::none());
    desk.refresh(REFRESH);
    desk.cx.update(|w, cx| {
        let app = desk.driver.desktop.read(cx);
        let palette = app.overlay.palette.as_ref().expect("pane menu");
        assert!(
            app.palette_items(palette, w, cx)
                .iter()
                .any(|(command, _, _)| *command == Command::from(Builtin::ClosePane))
        );
    });
    desk.cx.simulate_keystrokes("escape");
    desk.act(Builtin::ClosePane);
    assert_eq!(desk.state().focus, Some(other));
}

#[gpui::test]
fn dragging_a_file_and_its_divider_preserves_the_shell_layout(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let shell = desk.state().focus.expect("shell");
    let file = open_file(&mut desk);
    let before = desk.state().panes[0].tile;
    let grip = desk.bounds("pane-title-2").center();
    let target = desk.bounds("pane-header-1").center();
    let center = point(target.x, px(363.));
    desk.grab(grip);
    desk.drag_to(point(grip.x - px(24.), grip.y), Modifiers::none());
    assert!(
        desk.cx.update(|_, cx| cx.has_active_drag()),
        "title did not start a drag"
    );
    desk.drag_to(center, Modifiers::none());
    desk.release(center, Modifiers::none());
    let swapped = desk.state().panes[0].tile;
    assert_eq!(swapped.left, before.right, "file did not swap sides");

    let left = desk.bounds("file-tile-2");
    let right = desk.bounds("pane-header-1");
    let divider = point((left.right() + right.left()) * 0.5, px(280.));
    let destination = point(divider.x + px(72.), divider.y);
    desk.grab(divider);
    desk.drag_to(destination, Modifiers::none());
    let live = desk.state().panes[0].tile;
    assert!(live.left > swapped.left, "file divider did not resize live");
    desk.release(destination, Modifiers::none());
    assert_eq!(
        desk.state().panes[0].tile,
        live,
        "divider jumped on release"
    );
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.pane_target(), Some(Target::File(file)));
        assert_eq!(app.workspace.layout().ordered_panes(), [file, shell]);
        assert_eq!(app.workspace.shared_layout(0).blocks.len(), 1);
    });
}

#[gpui::test]
fn compact_buttons_and_pane_picker_can_switch_between_files_and_shells(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let shell = desk.state().focus.expect("shell");
    let id = open_file(&mut desk);
    desk.cx.simulate_resize(size(px(360.), px(780.)));
    desk.refresh(REFRESH);

    let terminal = desk.bounds("compact-pane-1");
    desk.cx.simulate_click(terminal.center(), Modifiers::none());
    desk.refresh(REFRESH);
    assert_eq!(desk.state().focus, Some(shell));
    assert!(desk.cx.debug_bounds("file-tile-2").is_none());
    let document = desk.bounds("compact-pane-2");
    desk.cx.simulate_click(document.center(), Modifiers::none());
    desk.refresh(REFRESH);
    assert!(desk.state().panes.is_empty());
    assert!(desk.cx.debug_bounds("file-tile-2").is_some());

    desk.act(Builtin::NextPane);
    assert_eq!(desk.state().focus, Some(shell));
    desk.act(Builtin::FindPane);
    desk.cx.simulate_keystrokes("r e p o r t enter");
    desk.refresh(REFRESH);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.pane_target(), Some(Target::File(id)));
    });

    desk.cx.simulate_resize(size(px(1300.), px(720.)));
    desk.refresh(REFRESH);
    desk.act(Builtin::ToggleFocusMode);
    desk.act(Builtin::ToggleSidebar);
    desk.cx.simulate_keystrokes("down enter");
    desk.refresh(REFRESH);
    assert_eq!(desk.state().focus, Some(shell));
}

#[gpui::test]
fn promoting_a_preview_keeps_its_read_until_the_pane_closes(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let pending = desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let (view, pending) = FileView::pending("/report.txt", cx);
            app.previews.preview =
                Selection::open(Arc::from([Arc::from("/report.txt")]), 0, |_| view);
            cx.notify();
            pending
        })
    });
    desk.refresh(REFRESH);
    let read = pending.try_recv().expect("preview started loading");
    let id = promote_preview(&mut desk);
    read.try_send(39).expect("pane kept the same read");
    desk.refresh(REFRESH);
    desk.act(Builtin::NextPane);
    let shell = desk.state().focus.expect("other terminal");
    let tile = desk.bounds("file-tile-2");
    show_preview(&mut desk);
    desk.cx.simulate_keystrokes("down escape");
    desk.refresh(REFRESH);
    assert_eq!(desk.state().focus, Some(shell));
    assert_eq!(tile, desk.bounds("file-tile-2"));
    read.try_send(73)
        .expect("closing another preview cancelled the read");
    desk.refresh(REFRESH);
    desk.act(Builtin::NextPane);
    desk.act(Builtin::ClosePane);
    desk.refresh(REFRESH);
    assert!(read.is_closed(), "closed pane retained its read");
    assert_eq!(desk.state().focus, Some(shell));
    desk.cx.update(|_, cx| {
        assert!(
            desk.driver
                .desktop
                .read(cx)
                .workspace
                .file_block(id)
                .is_none()
        );
    });
}

#[gpui::test]
fn a_moved_file_survives_terminal_exit(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let first = desk.state().focus.expect("original terminal");
    desk.split();
    let second = desk.state().focus.expect("split");
    let file = open_file(&mut desk);
    let title = desk.bounds("pane-title-3").center();
    let target = point(desk.bounds("pane-header-1").center().x, px(685.));
    desk.grab(title);
    desk.drag_to(point(title.x - px(24.), title.y), Modifiers::none());
    desk.drag_to(target, Modifiers::none());
    desk.release(target, Modifiers::none());
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert_eq!(
                app.workspace.layout().ordered_panes(),
                [first, file, second]
            );
            app.prune_pane(second, cx);
        });
    });
    desk.refresh(REFRESH);
    assert!(desk.cx.debug_bounds("file-tile-3").is_some());
    desk.cx.simulate_keystrokes("down");
    desk.refresh(REFRESH);
    assert!(file_offset(&mut desk, file) < px(0.));
    let close = desk.bounds("close-pane");
    desk.cx.simulate_click(close.center(), Modifiers::none());
    desk.refresh(REFRESH);
    assert_eq!(desk.state().focus, Some(first));
    assert!(desk.cx.debug_bounds("file-tile-3").is_none());
}

#[gpui::test]
fn close_other_panes_keeps_only_the_selected_block(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let shell = desk.state().focus.expect("shell");
    let file = open_file(&mut desk);
    desk.act(Builtin::NextPane);
    desk.act(Builtin::CloseOtherPanes);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.layout().ordered_panes(), [shell]);
        assert!(app.workspace.file_block(file).is_none());
    });
}

#[gpui::test]
fn closing_other_blocks_keeps_the_focused_file(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(cx, "return {workspace={close_confirmation='never'}}");
    let shell = desk.state().focus.expect("shell");
    let first = open_file(&mut desk);
    desk.act(Builtin::NextPane);
    let second = open_file(&mut desk);
    desk.act(Builtin::CloseOtherPanes);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert!(app.workspace.file_block(first).is_none());
            assert!(
                app.workspace
                    .catalog()
                    .pending_write(app.workspace.tabs().current().id)
            );
            app.prune_pane(shell, cx);
            assert_eq!(app.workspace.layout().ordered_panes(), [second]);
            assert_eq!(app.workspace.pane_target(), Some(Target::File(second)));
        });
    });
}

#[gpui::test]
fn a_file_in_a_floating_group_can_zoom_and_restore(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.split();
    desk.act(Builtin::FloatOrDockPane);
    let state = desk.state();
    let shell = state.focus.expect("floating shell");
    let before = state.panes.iter().find(|p| p.floating).expect("float").tile;
    let file = open_file(&mut desk);
    let tile = desk.bounds("file-tile-3");
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert!(app.workspace.layout().is_floating(file));
        assert_eq!(app.workspace.shared_layout(0).blocks.len(), 2);
    });
    for expected in [true, false] {
        let zoom = desk.bounds(if expected {
            "zoom-pane"
        } else {
            "restore-splits"
        });
        desk.cx.simulate_click(zoom.center(), Modifiers::none());
        desk.refresh(REFRESH);
        assert_eq!(desk.state().zoomed, expected);
    }
    assert_eq!(desk.bounds("file-tile-3"), tile);
    desk.act(Builtin::ClosePane);
    let after = desk.state();
    assert_eq!(after.focus, Some(shell));
    assert_eq!(
        after.panes.iter().find(|p| p.floating).expect("float").tile,
        before
    );
}

#[gpui::test]
fn a_terminal_drop_previews_its_own_area_beside_the_attached_file(cx: &mut TestAppContext) {
    for center in [false, true] {
        let mut desk = Workspace::open(cx);
        desk.split();
        let source = desk.state().focus.expect("split terminal");
        let file = open_file(&mut desk);
        let header = desk.bounds("pane-header-2");
        let grip = point(header.left() + px(42.), header.center().y);
        let target = desk.bounds("terminal-tile-1");
        let mut destination = target.center();
        if !center {
            destination.x = target.left() + px(30.);
        }

        desk.grab(grip);
        desk.drag_to(point(grip.x - px(24.), grip.y), Modifiers::none());
        assert!(
            desk.cx.update(|_, cx| cx.has_active_drag()),
            "drag did not start"
        );
        desk.drag_to(destination, Modifiers::none());
        let hint = desk.cx.update(|window, cx| {
            let app = desk.driver.desktop.read(cx);
            app.pane_drop_at(source, window, cx)
                .expect("drop target")
                .bounds()
        });
        desk.release(destination, Modifiers::none());
        assert_eq!(hint, desk.bounds("terminal-tile-2"), "center={center}");
        desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            assert!(app.workspace.layout().contains(file));
        });
    }
}

#[gpui::test]
fn the_palette_only_lists_configured_commands_that_can_run_here(cx: &mut TestAppContext) {
    let settings = r"
        return {
            actions = { QuartzBuild = function() end },
            panels = { QuartzLogs = { render = function() return {} end } },
        }
    ";
    let mut desk = Workspace::with_settings(cx, settings);
    desk.cx.simulate_accessibility_activation();
    open_file(&mut desk);

    for enabled in [false, true] {
        if enabled {
            desk.act(Builtin::NextPane);
        }
        desk.act(Builtin::OpenCommandPalette);
        desk.cx.simulate_keystrokes("q u a r t z");
        desk.refresh(REFRESH);
        let labels = accessible_labels(&mut desk, false);
        for name in ["QuartzBuild", "QuartzLogs"] {
            assert_eq!(labels.iter().any(|label| label == name), enabled, "{name}");
        }

        desk.cx.simulate_keystrokes("escape");
        desk.refresh(REFRESH);
    }
}

#[gpui::test]
fn terminal_commands_keep_the_palette_open_on_a_file_pane(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let shell = desk.state().focus.expect("initial terminal");
    let file = open_file(&mut desk);
    desk.act(Builtin::OpenCommandPalette);
    desk.cx.simulate_keystrokes("r e n a m e");
    desk.refresh(REFRESH);

    desk.cx.update(|w, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let rename = Command::from(Builtin::RenamePane);
            let close = Command::from(Builtin::ClosePane);
            assert!(!app.can_run(&rename, w));
            assert!(app.can_run(&close, w));
            assert!(!app.try_run(&rename, w, cx));
            let palette = app.overlay.palette.as_ref().expect("command palette");
            assert_eq!(palette.query.as_str(), "rename");
            assert_eq!(app.workspace.pane_target(), Some(Target::File(file)));

            app.run(&close, w, cx);
            assert!(app.overlay.palette.is_none());
            assert_eq!(app.workspace.pane_target(), Some(Target::Terminal(shell)));
            assert!(app.workspace.file_block(file).is_none());
        });
    });
}

#[gpui::test]
fn selecting_a_path_splits_the_focused_tile_and_quick_preview_stays_local(cx: &mut TestAppContext) {
    use crate::blocks::preview::PreviewRequest;
    let mut desk = Workspace::open(cx);
    let shell = desk.state().focus.unwrap();
    let path: Arc<str> = "/report.txt".into();
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.preview_files(None, PreviewRequest::QuickPath(Arc::clone(&path)), cx);
            assert!(app.previews.preview.is_some());
            assert_eq!(app.workspace.layout().ordered_panes(), [shell]);
            app.preview_key(&gpui::Keystroke::parse("escape").unwrap(), cx);
            app.preview_files(None, PreviewRequest::Path(path), cx);
            assert!(app.previews.preview.is_none());
            let Some(Target::File(file)) = app.workspace.pane_target() else {
                panic!("selected file did not receive focus");
            };
            assert_eq!(app.workspace.layout().ordered_panes(), [shell, file]);
            assert!(!app.workspace.layout().is_floating(file));
        });
    });
    desk.refresh(REFRESH);
    assert_eq!(
        desk.bounds("pane-header-1").size.height,
        desk.bounds("pane-header-2").size.height
    );
    desk.bounds("pane-menu-2");
}

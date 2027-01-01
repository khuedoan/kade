//! Check the editor and divider through a complete pointer gesture.

use super::{Builtin, HostEvent, REFRESH, TerminalEvent, Workspace};
use crate::layout;
use gpui::{Modifiers, Pixels, Point, TestAppContext, point, px, size};
use kade_config::commands::Direction;
use kade_protocol::api::window::SplitDirection;
use std::ops::Range;

#[gpui::test(iterations = 3)]
fn next_and_previous_follow_the_visible_layer_order_without_raising(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let dock = desk.state().focus.expect("dock");
    desk.act(Builtin::NewFloatingTerminal);
    let first = desk.state().focus.expect("first float");
    desk.reply(first, HostEvent::Ready);
    desk.act(Builtin::NewFloatingTerminal);
    let last = desk.state().focus.expect("second float");
    desk.reply(last, HostEvent::Ready);

    desk.act(Builtin::NextPane);
    assert_eq!(desk.state().focus, Some(dock));
    desk.cx
        .update(|_, cx| desk.driver.confirm_layout(cx).unwrap());
    desk.catalog(|_, snapshot| snapshot.windows[0].layout.floating.reverse());
    assert_eq!(desk.state().focus, Some(dock));
    let visible = |desk: &mut Workspace| {
        desk.state()
            .panes
            .into_iter()
            .map(|pane| pane.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(visible(&mut desk), [dock, last, first]);
    for zoomed in [false, true] {
        if zoomed {
            desk.act(Builtin::ZoomOrRestorePane);
        }

        for (action, order) in [
            (Builtin::PreviousPane, [first, last, dock]),
            (Builtin::NextPane, [last, first, dock]),
        ] {
            for target in order {
                desk.act(action);
                assert_eq!(
                    desk.state().focus,
                    Some(target),
                    "{action:?} zoomed={zoomed}"
                );
                assert_eq!(desk.state().zoomed, zoomed);
                if !zoomed {
                    assert_eq!(visible(&mut desk), [dock, last, first]);
                }
            }
        }
    }

    desk.act(Builtin::ZoomOrRestorePane);
    assert_eq!(visible(&mut desk), [dock, last, first]);
    desk.act(Builtin::NextPane);
    desk.act(Builtin::MinimizeFloat);
    assert_eq!(desk.state().focus, Some(dock));
    assert_eq!(visible(&mut desk), [dock, first]);
    for action in [Builtin::NextPane, Builtin::PreviousPane] {
        desk.act(action);
        assert_eq!(desk.state().focus, Some(first), "visited minimized float");
        desk.act(action);
        assert_eq!(desk.state().focus, Some(dock));
    }
}

#[gpui::test(iterations = 3)]
fn pane_commands_navigate_the_full_layout_while_zoomed(cx: &mut TestAppContext) {
    use kade_protocol::api::window::SplitAxis;

    let mut desk = Workspace::open(cx);
    let left = desk.state().focus.expect("left terminal");
    desk.split();
    let upper = desk.state().focus.expect("right terminal");
    desk.act(Builtin::PreferStackedSplits);
    desk.act(Builtin::NewTerminal);
    let lower = desk.state().focus.expect("new terminal");
    desk.reply(lower, HostEvent::Ready);
    desk.act(Builtin::ZoomOrRestorePane);
    let zoom = desk.state().panes[0].tile;

    for (command, expected) in [
        (Builtin::Focus(Direction::Up), upper),
        (Builtin::Focus(Direction::Up), upper),
        (Builtin::Focus(Direction::Down), lower),
        (Builtin::Focus(Direction::Left), left),
        (Builtin::Focus(Direction::Right), upper),
        (Builtin::NextPane, lower),
        (Builtin::NextPane, left),
        (Builtin::PreviousPane, lower),
    ] {
        desk.act(command);
        desk.refresh(REFRESH);
        let state = desk.state();
        assert!(state.zoomed, "{command:?}");
        assert_eq!(state.panes.len(), 1, "{command:?}");
        assert_eq!(state.focus, Some(expected), "{command:?}");
        assert_eq!(state.panes[0].id, expected);
        assert_eq!(state.panes[0].tile, zoom);
    }

    desk.act(Builtin::PreferSideBySideSplits);
    assert_eq!(desk.state().focus, Some(lower));
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(
            app.workspace.layout().next_split_axis(),
            SplitAxis::Horizontal
        );
    });
}

#[gpui::test(iterations = 3)]
fn a_split_has_its_final_side_and_focus_before_the_first_shell_reply(cx: &mut TestAppContext) {
    use SplitDirection::{BestFit, Down, Left, Right, Up};

    for (action, height, expected) in [
        (Left, 780., Left),
        (Right, 780., Right),
        (Up, 780., Up),
        (Down, 780., Down),
        (BestFit, 780., Right),
        (BestFit, 1500., Down),
    ] {
        let mut desk = Workspace::open(cx);
        desk.cx.simulate_resize(size(px(1300.), px(height)));
        desk.refresh(REFRESH);
        let anchor = desk.state().focus.expect("initial terminal");

        desk.act(Builtin::Split(action));
        let state = desk.state();
        let new = state.focus.expect("new terminal");
        assert_ne!(new, anchor);
        let [first, second] = &state.panes[..] else {
            panic!("expected two panes immediately after {action:?}");
        };
        let pair = (first.id, second.id);
        let (a, b) = (first.tile, second.tile);
        let order = match expected {
            Left | Right => {
                assert_eq!(a.right, b.left);
                assert_eq!((a.top, a.bottom), (b.top, b.bottom));
                assert!(((a.right - a.left) - (b.right - b.left)).abs() <= 1);
                if expected == Left {
                    (new, anchor)
                } else {
                    (anchor, new)
                }
            }
            Up | Down => {
                assert_eq!(a.bottom, b.top);
                assert_eq!((a.left, a.right), (b.left, b.right));
                assert!(((a.bottom - a.top) - (b.bottom - b.top)).abs() <= 1);
                if expected == Up {
                    (new, anchor)
                } else {
                    (anchor, new)
                }
            }
            BestFit => unreachable!(),
        };
        assert_eq!(pair, order, "{action:?}");

        for tick in 1..=9 {
            if tick == 7 {
                desk.reply(new, HostEvent::Ready);
            }
            desk.refresh(REFRESH);
            let next = desk.state();
            assert_eq!(next.focus, Some(new));
            let tiles: Vec<_> = next.panes.iter().map(|pane| (pane.id, pane.tile)).collect();
            assert_eq!(
                tiles,
                [(first.id, a), (second.id, b)],
                "{action:?} tick {tick}"
            );
        }
    }
}

fn divider(desk: &mut Workspace) -> i32 {
    let state = desk.state();
    let [left, right] = &state.panes[..] else {
        panic!("expected two editors");
    };
    assert_eq!(left.tile.right, right.tile.left, "overlap or gap");
    state.sidebar_width + left.tile.right
}

const fn at(x: i32) -> Point<Pixels> {
    point(px(layout::logical_pixels(x)), px(220.))
}

fn settled(desk: &mut Workspace, expected: i32) {
    for _ in 0..7 {
        assert_eq!(divider(desk), expected, "divider moved after release");
        desk.refresh(REFRESH);
    }
}

#[gpui::test(iterations = 3)]
fn snap_holds_through_a_small_reversal_and_releases_without_a_jump(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.open_editors();
    let center = divider(&mut desk);
    let tools = desk.bounds("sidebar");
    desk.grab(at(center));

    for (pointer, expected) in [(64, 64), (5, 0), (-5, 0), (-64, -64), (-4, 0)] {
        desk.drag_to(at(center + pointer), Modifiers::none());
        assert_eq!(divider(&mut desk), center + expected, "pointer {pointer}");
        assert_eq!(desk.bounds("sidebar"), tools);
    }
    desk.release(at(center - 4), Modifiers::none());
    settled(&mut desk, center);
}

#[gpui::test(iterations = 3)]
fn alt_tracks_the_pointer_inside_the_snap_zone_and_double_click_restores_balance(
    cx: &mut TestAppContext,
) {
    let mut desk = Workspace::open(cx);
    desk.open_editors();
    let center = divider(&mut desk);
    desk.grab(at(center));
    desk.drag_to(at(center + 64), Modifiers::none());

    let alt = Modifiers {
        alt: true,
        ..Modifiers::none()
    };
    let precise = center + 5;
    desk.drag_to(at(precise), alt);
    assert_eq!(divider(&mut desk), precise);
    desk.release(at(precise), alt);
    settled(&mut desk, precise);

    desk.double_click(at(precise), at(precise + 1));
    settled(&mut desk, center);
}

fn advertised_stops(desk: &mut Workspace, area: Range<i32>) -> [i32; 2] {
    desk.cx.simulate_accessibility_activation();
    let nodes = super::accessible_nodes(desk, true);
    let divider = nodes["nodes"]
        .as_object()
        .expect("accessible controls")
        .values()
        .map(|node| &node["aria"])
        .find(|props| {
            props["label"]
                .as_str()
                .is_some_and(|name| name.starts_with("Divider between "))
        })
        .expect("split control");

    let span = f64::from(area.end - area.start);
    ["min_numeric_value", "max_numeric_value"].map(|key| {
        let ratio = divider[key].as_f64().expect("advertised split limit");
        area.start + layout::whole_units((span * ratio).round())
    })
}

#[gpui::test(iterations = 3)]
fn the_minimum_width_holds_and_the_editor_gets_its_resize_before_release(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.open_editors();
    let center = divider(&mut desk);
    let state = desk.state();
    let origin = state.sidebar_width;
    let [leftmost, rightmost] =
        advertised_stops(&mut desk, origin..origin + state.panes[1].tile.right);
    assert!(origin < leftmost && leftmost < center);
    let editor = state.panes[1].id;
    let previous = state.panes[1].grid;
    desk.grab(at(center));
    desk.cx
        .update(|_, cx| desk.driver.drain(editor, cx).unwrap());

    desk.drag_to(at(1270), Modifiers::none());
    let limit = divider(&mut desk);
    assert!((center + 1..1270).contains(&limit));
    assert_eq!(
        limit, rightmost,
        "drag stopped outside the advertised limit"
    );
    let grid = desk.take_resize(editor);
    assert!(grid.columns < previous.columns);
    assert_eq!(grid.rows, previous.rows);
    assert_eq!(desk.state().panes[1].frame_grid, Some(previous));
    desk.drag_to(at(1290), Modifiers::none());
    assert_eq!(divider(&mut desk), limit);

    desk.reply(
        editor,
        HostEvent::Terminal(TerminalEvent::Resized(grid.try_into().unwrap())),
    );
    let output = TerminalEvent::Output(b"\x1b[Hresized".to_vec());
    desk.reply(editor, HostEvent::Terminal(output));
    desk.refresh(REFRESH);
    assert_eq!(desk.state().panes[1].frame_grid, Some(grid));

    desk.release(at(1290), Modifiers::none());
    settled(&mut desk, limit);

    desk.grab(at(limit));
    let near_sidebar = at(origin + 4);
    desk.drag_to(near_sidebar, Modifiers::none());
    assert_eq!(divider(&mut desk), leftmost);
    desk.release(near_sidebar, Modifiers::none());
    settled(&mut desk, leftmost);
}

fn stacked_divider(desk: &mut Workspace) -> i32 {
    let state = desk.state();
    let [upper, lower] = &state.panes[..] else {
        panic!("expected two stacked panes");
    };
    assert_eq!(upper.tile.bottom, lower.tile.top, "overlap or gap");
    upper.tile.bottom
}

#[gpui::test(iterations = 3)]
fn stacked_panes_hold_both_height_limits_and_resize_each_shell_before_release(
    cx: &mut TestAppContext,
) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::Split(SplitDirection::Down));
    let lower = desk.state().focus.unwrap();
    desk.reply(lower, HostEvent::Ready);
    desk.refresh(REFRESH);

    let height = desk.state().panes[1].tile.bottom;
    let center = stacked_divider(&mut desk);
    let [top, bottom] = advertised_stops(&mut desk, 0..height);
    assert!(0 < top && top < center && center < bottom && bottom < height);

    let at_height = |y| point(px(600.), px(layout::logical_pixels(y)));
    for (pointer, limit) in [(4, top), (height - 4, bottom)] {
        let grip = at_height(stacked_divider(&mut desk));
        desk.grab(grip);
        let before = desk.state();
        for pane in &before.panes {
            desk.cx
                .update(|_, cx| desk.driver.drain(pane.id, cx).unwrap());
        }

        let destination = at_height(pointer);
        desk.drag_to(destination, Modifiers::none());
        assert_eq!(stacked_divider(&mut desk), limit);
        for (old, pane) in before.panes.iter().zip(desk.state().panes) {
            let requested = desk.take_resize(pane.id);
            assert_eq!(pane.id, old.id);
            assert_eq!(requested.columns, old.grid.columns);
            assert_eq!(
                requested.rows.cmp(&old.grid.rows),
                pane.tile.height().cmp(&old.tile.height()),
                "the shell must resize in the same direction as its pane"
            );
            desk.reply(
                pane.id,
                HostEvent::Terminal(TerminalEvent::Resized(requested.try_into().unwrap())),
            );
        }

        desk.release(destination, Modifiers::none());
        for _ in 0..7 {
            assert_eq!(stacked_divider(&mut desk), limit, "moved after release");
            desk.refresh(REFRESH);
        }
    }
}

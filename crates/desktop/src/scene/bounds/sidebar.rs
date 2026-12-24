//! Exercise visible controls through the desktop event handlers.

use super::{Builtin, REFRESH, Workspace};
use crate::hosts::HostViewId;
use crate::layout::logical_pixels;
use gpui::{Modifiers, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, point, px};

fn swipe(desk: &mut Workspace, phase: TouchPhase, dx: f32, dy: f32) -> i32 {
    desk.cx.simulate_event(ScrollEvent {
        position: point(px(620.), px(22.)),
        delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
        touch_phase: phase,
        ..ScrollEvent::default()
    });
    desk.refresh(REFRESH);
    desk.state().sidebar_width
}

#[gpui::test(iterations = 3)]
fn only_motion_from_the_current_swipe_changes_sidebar_visibility(cx: &mut TestAppContext) {
    use TouchPhase::{Cancelled, Ended, Moved, Started};

    for (edge, close) in [("left", -24.), ("right", 24.)] {
        let settings = format!("return {{ workspace = {{ sidebar_position = '{edge}' }} }}");
        let mut desk = Workspace::with_settings(cx, &settings);
        let width = desk.state().sidebar_width;
        assert!(width > 0);

        for phase in [Started, Cancelled, Started, Started] {
            assert_eq!(
                swipe(&mut desk, phase, close, 0.),
                width,
                "{edge}, {phase:?}"
            );
        }
        assert_eq!(swipe(&mut desk, Moved, close, close), width);
        assert_eq!(swipe(&mut desk, Moved, close, 0.), width);
        assert_eq!(swipe(&mut desk, Ended, close, 0.), 0);

        assert_eq!(swipe(&mut desk, Started, -close, 0.), 0);
        assert_eq!(swipe(&mut desk, Moved, -close, 0.), width);
        assert_eq!(swipe(&mut desk, Ended, 0., 0.), width);
    }
}

#[gpui::test]
fn docked_actions_stay_on_a_fixed_grid_through_a_drag_and_reversal(cx: &mut TestAppContext) {
    use crate::components::chrome::metrics;

    for edge in ["left", "right"] {
        let settings = format!("return {{ workspace = {{ sidebar_position = '{edge}' }} }}");
        let mut desk = Workspace::with_settings(cx, &settings);
        let toggle = desk.bounds("sidebar");
        let divider = |width: f32| if edge == "left" { width } else { 1300. - width };
        let grip = |width| point(px(divider(width - 3.)), px(240.));
        desk.grab(grip(240.));

        desk.drag_to(grip(241.), Modifiers::none());
        assert_eq!(desk.state().sidebar_width, 240, "ignore click jitter");

        for width in [276, 241, 240, 239, 220, 240] {
            desk.drag_to(grip(logical_pixels(width)), Modifiers::none());
            assert_eq!(desk.state().sidebar_width, width);
            let width = logical_pixels(width);
            assert_eq!(desk.bounds("sidebar"), toggle);

            let actions = ["new-tab", "commands", "activity"];
            let mut distance = metrics::HEADER_CENTER;
            for action in actions {
                let center = desk.bounds(action).center();
                assert_eq!(center.y, toggle.center().y, "{edge} {action}");
                assert_eq!(
                    (center.x - px(divider(width))).abs(),
                    px(distance),
                    "{edge} {action}"
                );
                distance += metrics::SIDEBAR_PITCH;
            }

            let connect = desk.bounds("connect-host").center();
            let session = desk.bounds("new-session").center();
            assert_eq!(connect.y, session.y);
            assert_eq!(connect.x - session.x, px(metrics::SIDEBAR_PITCH));
        }

        desk.release(grip(240.), Modifiers::none());
        assert_eq!(desk.bounds("sidebar"), toggle);
    }
}

#[gpui::test(iterations = 3)]
fn width_reset_accepts_jitter_but_a_real_drag_wins_on_either_edge(cx: &mut TestAppContext) {
    for (edge, sign) in [("left", 1.), ("right", -1.)] {
        let settings = format!(
            "return {{ workspace = {{ sidebar_position = '{edge}', sidebar_width = 280 }} }}"
        );
        let mut desk = Workspace::with_settings(cx, &settings);
        let divider = |width| {
            let x = logical_pixels(width) - 3.;
            point(px(if edge == "left" { x } else { 1300. - x }), px(260.))
        };
        let tools = desk.bounds("sidebar");
        let start = divider(280);
        let end = divider(324);
        desk.grab(start);
        desk.drag_to(end, Modifiers::none());
        assert_eq!(desk.state().sidebar_width, 324);
        desk.release(end, Modifiers::none());
        assert_eq!(desk.state().sidebar_width, 324);

        let with_jitter = point(end.x + px(sign), end.y);
        desk.double_click(end, with_jitter);
        assert_eq!(desk.state().sidebar_width, 280);
        assert_eq!(desk.bounds("sidebar"), tools);

        desk.double_click(start, end);
        assert_eq!(desk.state().sidebar_width, 324);
        desk.double_click(end, end);
        desk.refresh(REFRESH);
        assert_eq!(desk.state().sidebar_width, 280);
        assert_eq!(desk.bounds("sidebar"), tools);
    }
}

#[gpui::test(iterations = 3)]
fn the_revealed_exit_button_restores_the_split_and_its_focus(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.split();
    let before = desk.state();
    let controls = desk.bounds("sidebar");
    assert!(desk.cx.debug_bounds("new-in-directory").is_none());
    assert!(desk.cx.debug_bounds("exit-focus").is_none());

    desk.act(Builtin::ToggleFocusMode);
    let grid = desk.state().panes[0].tile;
    assert_eq!(desk.state().sidebar_width, 0);
    desk.cx
        .simulate_mouse_move(point(px(1270.), px(4.)), None, Modifiers::none());
    desk.refresh(REFRESH);
    let exit = desk.bounds("exit-focus");
    desk.cx
        .simulate_mouse_move(exit.center(), None, Modifiers::none());
    desk.refresh(REFRESH);
    assert_eq!(desk.bounds("exit-focus"), exit);
    assert_eq!(desk.state().panes[0].tile, grid);

    desk.cx.simulate_click(exit.center(), Modifiers::none());
    for _ in 0..4 {
        desk.refresh(REFRESH);
        let state = desk.state();
        assert_eq!(state.focus, before.focus);
        assert_eq!(state.sidebar_width, before.sidebar_width);
        assert_eq!(state.panes.len(), before.panes.len());
        assert_eq!(desk.bounds("sidebar"), controls);
        assert!(desk.cx.debug_bounds("exit-focus").is_none());
    }
}

#[gpui::test]
fn terminal_modes_close_the_focus_mode_pane_list(cx: &mut TestAppContext) {
    for action in [Builtin::FindTerminalText, Builtin::EnterCopyMode] {
        let mut desk = Workspace::open(cx);
        let pane = desk.state().focus.expect("focused terminal");
        desk.act(Builtin::ToggleFocusMode);
        desk.act(Builtin::ToggleSidebar);
        let selector = desk.bounds("tab-selector");

        desk.cx.update(|w, cx| {
            assert!(desk.driver.desktop.read(cx).can_run(&action.into(), w));
        });
        desk.refresh(REFRESH);
        assert_eq!(desk.bounds("tab-selector"), selector);

        desk.act(action);
        assert!(desk.cx.debug_bounds("tab-selector").is_none());
        assert_eq!(desk.state().focus, Some(pane));
    }
}

#[gpui::test]
fn the_tab_picker_and_sidebar_have_distinct_new_tab_buttons(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.cx.simulate_accessibility_activation();
    desk.act(Builtin::SwitchTab);
    let labels = super::accessible_labels(&mut desk, true);
    let buttons = labels
        .iter()
        .filter(|label| label.as_str() == "New tab" || label.starts_with("New tab ·"))
        .count();
    assert_eq!(buttons, 2, "{labels:?}");
}

#[gpui::test]
fn collapsed_sessions_keep_the_highest_priority_split_status(cx: &mut TestAppContext) {
    use super::accessible_nodes;
    let mut desk = Workspace::open(cx);
    let first = desk.state().focus.unwrap();
    desk.split();
    desk.cx
        .update(|_, cx| desk.driver.publish_tabs(cx))
        .unwrap();
    let status =
        serde_json::from_str(r#"{"state":"blocked","kind":"permission","app":"Codex"}"#).unwrap();
    desk.cx
        .update(|_, cx| desk.driver.activity(&[(first, &status)], cx))
        .unwrap();
    desk.cx.simulate_accessibility_activation();
    let shown = |desk: &mut Workspace, expected: &str| {
        accessible_nodes(desk, true)["nodes"]
            .as_object()
            .unwrap()
            .values()
            .any(|node| node["aria"]["description"] == expected)
    };
    assert!(shown(&mut desk, "Pane 2 of 2 · Waiting for permission"));
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.toggle_sidebar_group(
                HostViewId::current(cx),
                app.workspace.current_tab_session(),
                cx,
            );
        });
    });
    assert!(shown(&mut desk, "Waiting for permission"));
    desk.cx
        .update(|_, cx| desk.driver.activity(&[], cx))
        .unwrap();
    assert!(!shown(&mut desk, "Waiting for permission"));
}

#[gpui::test]
fn filtering_a_hidden_sidebar_keeps_it_open_next_time(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(cx, "return {}");
    let mut remembered_after = |action| {
        desk.act(action);
        desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            app.workspace.preferences().sidebar_open
        })
    };

    assert!(!remembered_after(Builtin::ToggleSidebar));
    assert!(remembered_after(Builtin::FilterSidebar));
}

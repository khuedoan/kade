//! Deliberately give the expected and captured scenes the same wrong answer.

use super::{
    Action, Builtin, Capture, Defect, FIRST, Gap, Gesture, Issue, Region, Route, TICK, Trace,
};
use crate::trace;
use std::mem;

fn resize(left: i32, pointer: i32) -> Trace {
    let scene = |x, content| {
        let mut scene = super::editor(x, content);
        let mut grid = super::marker("grid", Region::Grid, 50, 1);
        grid.bounds.width = 424;
        scene.push(grid);
        scene
    };
    let mut trace = super::model(vec![
        super::frame(1, scene(left, 10)),
        super::frame(2, scene(left, 11)),
        super::frame(3, scene(left, 11)),
    ]);
    trace.before = scene(200, 10);
    trace.inputs[0].pointer = Some([pointer, 12]);
    trace.reply_at = Some(TICK + 1);
    trace.settled_at = 2 * TICK;
    trace
}

#[test]
fn a_single_pointer_cannot_move_the_divider_again_while_waiting_for_resize() {
    for (gesture, route, stop, pointer) in [
        (Gesture::SplitDrag, Route::Drag, 245, 245),
        (Gesture::SplitPrecise, Route::Drag, 248, 248),
        (Gesture::SplitSnap, Route::Drag, 250, 248),
        (Gesture::SplitClamp, Route::Drag, 320, 460),
        (Gesture::SplitBalance, Route::Pointer, 250, 210),
    ] {
        let action = super::case(Action::Direct(gesture), route);
        let reference = resize(stop, pointer);
        trace::inspect(&action, &reference).expect("one motion and a delayed reply");

        for sequence in [Some(FIRST + 1), None] {
            let mut trace = reference.clone();
            let mut shifted = trace.frames[0].clone();
            shifted.at += TICK / 2;
            shifted.sequence = sequence;
            shifted.expected[2].bounds.x += 15;
            super::image(&mut shifted)[2].bounds.x += 15;

            if sequence.is_some() {
                trace.frames[1].sequence = Some(FIRST + 2);
                trace.frames[2].sequence = Some(FIRST + 3);
            }
            trace.frames.insert(1, shifted);
            trace.reply_at = Some(2 * TICK);

            for sample in [trace.frames[1].capture.clone(), Capture::Held] {
                trace.frames[1].capture = sample;
                let problem =
                    trace::inspect(&action, &trace).expect_err("motion without new input");
                assert_eq!(problem.frame, 1, "{gesture:?}");
                assert_eq!(problem.issue, Issue::Unverified(Gap::InvalidReference));
            }
        }
    }
}

#[test]
fn precision_tracks_the_pointer_and_never_borrows_a_snap_target() {
    let precise = super::case(Action::Direct(Gesture::SplitPrecise), Route::Drag);
    trace::inspect(&precise, &resize(248, 248)).expect("Alt follows the last pointer");
    let err = trace::inspect(&precise, &resize(250, 248)).expect_err("unexpected snap");
    assert_eq!(err.issue, Issue::Unverified(Gap::InvalidReference));

    let mut keyboard = resize(248, 248);
    keyboard.inputs[0].pointer = None;
    let accessible = super::case(Action::Direct(Gesture::SplitDrag), Route::Accessibility);
    trace::inspect(&accessible, &keyboard).expect("accessibility needs no pointer");
}

#[test]
fn snap_and_balance_use_the_midpoint_of_the_split_grid() {
    for (action, route, pointer) in [
        (Gesture::SplitSnap, Route::Drag, 248),
        (Gesture::SplitBalance, Route::Pointer, 210),
    ] {
        let split = super::case(Action::Direct(action), route);
        trace::inspect(&split, &resize(250, pointer)).expect("centered divider");
        let err = trace::inspect(&split, &resize(252, pointer)).expect_err("off center");
        assert_eq!(err.issue, Issue::Unverified(Gap::InvalidReference));
    }

    let balance = super::case(Action::Direct(Gesture::SplitBalance), Route::Pointer);
    let err =
        trace::inspect(&balance, &resize(250, 98)).expect_err("double click outside the grip");
    assert_eq!(err.issue, Issue::Unverified(Gap::InvalidReference));
}

#[test]
fn a_clamped_divider_stops_between_its_origin_and_the_pointer() {
    let clamp = super::case(Action::Direct(Gesture::SplitClamp), Route::Drag);
    for (x, pointer) in [(320, 460), (100, 61)] {
        trace::inspect(&clamp, &resize(x, pointer)).expect("clamped before the pointer");
        let err =
            trace::inspect(&clamp, &resize(x, 200)).expect_err("limit in the wrong direction");
        assert_eq!(err.issue, Issue::Unverified(Gap::InvalidReference));
    }
}

#[test]
fn stacked_splits_use_the_vertical_midpoint_and_limit() {
    let stacked = |position, pointer| {
        let mut trace = resize(position, pointer);
        trace.inputs[0].pointer = Some([12, pointer]);
        let rotate = |scene: &mut super::Scene| {
            for item in scene {
                let bounds = &mut item.bounds;
                mem::swap(&mut bounds.x, &mut bounds.y);
                mem::swap(&mut bounds.width, &mut bounds.height);
            }
        };
        rotate(&mut trace.before);
        for sample in &mut trace.frames {
            rotate(&mut sample.expected);
            rotate(super::image(sample));
        }
        trace
    };

    let snap = super::case(Action::Direct(Gesture::SplitSnap), Route::Drag);
    trace::inspect(&snap, &stacked(250, 248)).expect("stacked midpoint");
    let err = trace::inspect(&snap, &stacked(246, 248)).expect_err("wrong midpoint");
    assert_eq!(err.issue, Issue::Unverified(Gap::InvalidReference));

    let clamp = super::case(Action::Direct(Gesture::SplitClamp), Route::Drag);
    trace::inspect(&clamp, &stacked(320, 460)).expect("minimum height");
    let err = trace::inspect(&clamp, &stacked(320, 89)).expect_err("wrong direction");
    assert_eq!(err.issue, Issue::Unverified(Gap::InvalidReference));
}

#[test]
fn a_cancelled_swipe_cannot_change_the_sidebar_even_for_one_tick() {
    let cancel = super::case(Action::Direct(Gesture::CancelSidebarSwipe), Route::Touch);
    let mut before = super::editor(200, 10);
    before.push(super::marker("list", Region::Sidebar, 0, 1));
    before.push(super::marker("grid", Region::Grid, 80, 1));
    let mut trace = super::model(vec![
        super::frame(1, before.clone()),
        super::frame(2, before.clone()),
    ]);
    trace.before = before;
    trace::inspect(&cancel, &trace).expect("no sidebar change");

    super::image(&mut trace.frames[0]).retain(|m| m.region != Region::Sidebar);
    let err = trace::inspect(&cancel, &trace).expect_err("sidebar disappeared");
    assert_eq!(err.issue, Issue::Failed(Defect::UnexpectedPaint));
}

#[test]
fn cancelling_a_tab_swipe_requires_no_picker_and_rejects_a_single_flash() {
    let cancel = super::case(Action::Direct(Gesture::CancelTabSwipe), Route::Drag);
    let before = vec![
        super::marker("tab-selector", Region::Tabs, 60, 1),
        super::marker("grid", Region::Grid, 80, 1),
    ];
    let mut trace = super::model(vec![
        super::frame(1, before.clone()),
        super::frame(2, before.clone()),
    ]);
    trace.before = before;
    trace.inputs[0].pointer = Some([80, 12]);
    trace::inspect(&cancel, &trace).expect("the picker stays closed");

    let picker = super::marker("tab picker", Region::Palette, 32, 1);
    super::image(&mut trace.frames[0]).push(picker);
    let err = trace::inspect(&cancel, &trace).expect_err("the picker flashed");
    assert_eq!(err.issue, Issue::Failed(Defect::UnexpectedPaint));
}

#[test]
fn an_unrelated_notice_cannot_supply_the_first_response() {
    for (action, route, region) in [
        (Gesture::HostReorder, Route::Drag, Region::Sidebar),
        (Gesture::SidebarReset, Route::Pointer, Region::Sidebar),
        (
            Gesture::SidebarResize,
            Route::Accessibility,
            Region::Sidebar,
        ),
        (Gesture::SessionMenu, Route::Pointer, Region::Palette),
        (Gesture::TabOptions, Route::Pointer, Region::Palette),
        (Gesture::TabOptions, Route::Accessibility, Region::Palette),
    ] {
        let target = super::case(Action::Direct(action), route);
        let mut before = super::editor(200, 10);
        before.push(super::marker("grid", Region::Grid, 80, 1));
        before.push(super::marker(
            "window controls",
            Region::WindowControls,
            0,
            1,
        ));
        let mut after = before.clone();
        after.push(super::marker("target", region, 30, 1));
        let mut trace = super::model(vec![super::frame(1, after.clone()), super::frame(2, after)]);
        trace.before = before;
        trace.inputs[0].pointer = Some([35, 12]);
        trace::inspect(&target, &trace).unwrap_or_else(|error| panic!("{action:?} {error:?}"));

        for sample in &mut trace.frames {
            sample.expected.last_mut().unwrap().region = Region::Notice;
            super::image(sample).last_mut().unwrap().region = Region::Notice;
        }
        let err = trace::inspect(&target, &trace).expect_err("wrong target");
        assert_eq!(err.issue, Issue::Unverified(Gap::InvalidReference));
    }
}

#[test]
fn adding_a_pane_can_recenter_the_rail_but_cannot_move_window_controls() {
    let add = super::case(Action::Command(Builtin::NewTerminal), Route::PaneRail);
    let page = |add_x, controls_x, pane, output| {
        vec![
            super::marker("window", Region::Window, 0, 1),
            super::marker("controls", Region::WindowControls, controls_x, 1),
            super::marker("compact-new-pane", Region::Control, add_x, 1),
            super::marker("focus", Region::Grid, 80, pane),
            super::marker("shell", Region::Terminal, 80, output),
        ]
    };

    let mut trace = super::model(vec![
        super::frame(1, page(250, 0, 7, 10)),
        super::frame(2, page(250, 0, 7, 11)),
        super::frame(3, page(250, 0, 7, 11)),
    ]);
    trace.before = page(226, 0, 5, 10);
    trace.inputs[0].pointer = Some([238, 12]);
    trace.reply_at = Some(TICK + 1);
    trace.settled_at = 2 * TICK;
    trace::inspect(&add, &trace).expect("recenter once, then show the shell");

    trace.frames[0] = super::frame(1, page(250, 1, 7, 10));
    let err = trace::inspect(&add, &trace).expect_err("window controls shifted");
    assert_eq!(err.issue, Issue::Unverified(Gap::InvalidReference));
}

#[test]
fn a_new_session_tab_needs_both_local_selection_and_a_shell_reply() {
    for route in [Route::Pointer, Route::Accessibility] {
        let add = super::case(Action::Direct(Gesture::SessionAdd), route);
        let selected = |content| {
            let mut scene = super::editor(200, content);
            scene.push(super::marker("new tab", Region::Tabs, 20, 1));
            scene
        };
        let mut trace = super::model(vec![
            super::frame(1, selected(10)),
            super::frame(2, selected(11)),
            super::frame(3, selected(11)),
        ]);
        trace.reply_at = Some(TICK + 1);
        trace.settled_at = 2 * TICK;
        trace::inspect(&add, &trace).expect("selection then shell reply");

        trace.reply_at = None;
        let err = trace::inspect(&add, &trace).expect_err("missing shell");
        assert_eq!(err.issue, Issue::Unverified(Gap::Reply));
    }
}

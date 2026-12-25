//! Exercise cached row listeners and live tab metadata through the same window.

use super::fixture::{Frame, Split};
use anyhow::{Context as _, Result, ensure};
use gpui::{
    Bounds, HeadlessAppContext, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    PlatformInput, Point, ScrollDelta, ScrollEvent, point, px,
};
use image::imageops::crop_imm;
use kade_desktop::metrics;
use kade_desktop::scene::{self, Builtin, TerminalEvent};
use kade_protocol::terminal::ProgramStatus;
use std::time::Duration;

const SESSION: usize = 1;
const FIRST: usize = 2;
const SECOND: usize = 3;

pub(super) fn run(cx: &mut HeadlessAppContext) -> Result<()> {
    program_icons(cx)?;
    let mut view = Split::try_new(cx)?;
    view.scale(1.);
    drop(view.frame("list-initial")?);

    activity(&mut view)?;
    metadata(&mut view)?;
    click_and_drag(&mut view)?;
    filtering(&mut view)?;
    scrolling(&mut view)
}

fn program_icons(cx: &mut HeadlessAppContext) -> Result<()> {
    let mut view = Split::try_new(cx)?;
    view.scale(1.);
    let pane = view.new_tab("Shell")?;
    view.cx.update(|cx| view.driver.publish_tabs(cx))?;
    view.cx.update(|cx| {
        scene::configure(
            r##"return { theme = { mode = "dark", dark = { accent = "#ff80ff" } } }"##,
            cx,
        )
    })?;

    let mut icons = Vec::new();
    for name in ["zsh", "Claude Code", "Codex", "OpenCode"] {
        let status = serde_json::from_value(serde_json::json!({"state":"idle", "app":name}))?;
        view.cx
            .update(|cx| view.driver.activity(&[(pane, &status)], cx))?;
        let frame = view.frame(&format!("tab-icon-{name}"))?;
        let tab = view
            .cx
            .update(|cx| view.driver.sidebar_row(SECOND, cx))
            .context("agent tab")?;
        let size = px(metrics::TAB_ICON);
        let icon = crop_imm(
            &frame.image,
            (tab.left() + px(metrics::TEXT_INSET)).into(),
            (tab.center().y - size / 2.).into(),
            size.into(),
            size.into(),
        )
        .to_image();
        let ink: Vec<_> = icon.pixels().map(|p| p[0] > p[1] && p[2] > p[1]).collect();
        ensure!(ink.contains(&true), "missing pink accent on {name}");
        ensure!(!icons.contains(&ink), "repeated tab icon for {name}");
        icons.push(ink);
    }
    Ok(())
}

fn row(view: &mut Split<'_>, index: usize) -> Result<Point<Pixels>> {
    view.cx
        .update(|cx| view.driver.sidebar_row(index, cx))
        .map(|bounds| bounds.center())
        .with_context(|| format!("missing visible row {index}"))
}

fn hover(view: &mut Split<'_>, position: Point<Pixels>) -> Result<()> {
    view.dispatch(PlatformInput::MouseMove(MouseMoveEvent {
        position,
        ..MouseMoveEvent::default()
    }))
}

fn down(view: &mut Split<'_>, position: Point<Pixels>) -> Result<()> {
    view.dispatch(PlatformInput::MouseDown(MouseDownEvent {
        button: MouseButton::Left,
        click_count: 1,
        position,
        ..MouseDownEvent::default()
    }))
}

fn up(view: &mut Split<'_>, position: Point<Pixels>) -> Result<()> {
    view.dispatch(PlatformInput::MouseUp(MouseUpEvent {
        button: MouseButton::Left,
        click_count: 1,
        position,
        ..MouseUpEvent::default()
    }))
}

fn same_sidebar(left: &Frame, right: &Frame, columns: usize) -> bool {
    left.image.dimensions() == right.image.dimensions()
        && left
            .image
            .rows()
            .zip(right.image.rows())
            .all(|(a, b)| a.take(columns).eq(b.take(columns)))
}

fn report_age(
    view: &mut Split<'_>,
    idle: &ProgramStatus,
    status: &ProgramStatus,
    start: &Frame,
) -> Result<()> {
    let width = usize::try_from(view.state()?.sidebar_width)?;
    let first = view
        .cx
        .update(|cx| view.driver.sidebar_row(1, cx))
        .context("missing report below the Blocked heading")?;

    let right = first.right() - px(metrics::TEXT_INSET);
    let line = px(metrics::ICON);
    let top = first.top() + px(1.5 * metrics::STEP) + line;
    let age = Bounds::from_corners(point(right - 2. * line, top), point(right, top + line));

    view.cx.advance_clock(Duration::from_secs(59));
    view.cx.update(|cx| {
        view.driver
            .activity(&[(view.left, idle), (view.right, status)], cx)
    })?;
    let almost = view.frame("activity-59s")?;
    ensure!(same_sidebar(start, &almost, width), "age changed too soon");

    view.cx.advance_clock(Duration::from_secs(1));
    let minute = view.frame("activity-1m")?;
    ensure!(
        start.image.dimensions() == minute.image.dimensions(),
        "resized during idle"
    );
    let sidebar = u32::try_from(width)?;
    let mut changed = false;
    for ((x, y, before), after) in start.image.enumerate_pixels().zip(minute.image.pixels()) {
        if x >= sidebar || before == after {
            continue;
        }
        ensure!(
            age.contains(&point(Pixels::from(x), Pixels::from(y))),
            "sidebar changed outside the age cell at ({x}, {y})"
        );
        changed = true;
    }
    ensure!(changed, "duplicate reset the age");
    Ok(())
}

fn activity(view: &mut Split<'_>) -> Result<()> {
    let focus = view.state()?.focus;
    view.command(Builtin::ToggleActivitySidebar)?;
    let empty = view.frame("activity-empty")?;

    let idle = serde_json::from_str(r#"{"state":"idle","app":"editor","msg":"Ready"}"#)?;
    view.cx
        .update(|cx| view.driver.activity(&[(view.left, &idle)], cx))?;
    let waiting = view.frame("activity-idle")?;
    ensure!(waiting.image != empty.image, "idle report was lost");

    let status =
        serde_json::from_str(r#"{"state":"blocked","title":"Review","msg":"Select a target"}"#)?;
    view.cx.update(|cx| {
        view.driver
            .activity(&[(view.left, &idle), (view.right, &status)], cx)
    })?;
    let blocked = view.frame("activity-priority")?;
    ensure!(blocked.image != waiting.image, "blocked report was lost");

    report_age(view, &idle, &status, &blocked)?;

    let button = point(px(24.), px(683.));
    hover(view, button)?;
    down(view, button)?;
    up(view, button)?;
    drop(view.frame("activity-options")?);
    for _ in 0..4 {
        view.key("down")?;
    }
    view.key("enter")?;
    hover(view, point(px(460.), px(215.)))?;
    let session = view.frame("activity-session")?;
    ensure!(
        !same_sidebar(&session, &blocked, 140),
        "session grouping was ignored"
    );
    ensure!(
        view.state()?.focus == focus,
        "filter switched the active pane"
    );

    view.cx.update(|cx| view.driver.activity(&[], cx))?;
    view.command(Builtin::ToggleActivitySidebar)?;
    drop(view.frame("activity-return")?);

    Ok(())
}

fn metadata(view: &mut Split<'_>) -> Result<()> {
    view.output(view.right, b"\x1b]2;Initial title\x07")?;
    let title = view.frame("list-title")?;
    ensure!(
        title.paints.tab_lists > 0,
        "tab title failed to invalidate the list"
    );
    view.output(
        view.right,
        b"\x1b]2;Initial title: /tmp/terminal-workspace\x07",
    )?;
    let path = view.frame("list-path")?;
    ensure!(
        path.paints.tab_lists > 0,
        "directory change missing from tab list"
    );
    ensure!(title.image != path.image, "directory not drawn");

    view.output(view.right, b"\x1b]7;file:///tmp/project%20one\x07")?;
    let reported = view.frame("list-reported-path")?;
    ensure!(
        reported.paints.tab_lists > 0 && reported.image != path.image,
        "a directory report without a title change left the old path"
    );
    let stable = view.frame("list-reported-path-idle")?;
    ensure!(
        stable.paints.tab_lists == 0 && stable.image == reported.image,
        "unchanged path did not reuse its tab row"
    );

    view.output(view.right, b"\x1b]7;file://unrelated/tmp/stale\x07")?;
    let fallback = view.frame("list-fallback-path")?;
    ensure!(
        fallback.image == path.image,
        "stale directory on another host"
    );

    let status = serde_json::from_str(r#"{"state":"blocked","msg":"build"}"#)?;
    view.send(view.right, TerminalEvent::Program(status))?;
    let blocked = view.frame("list-activity")?;
    ensure!(
        blocked.paints.tab_lists > 0,
        "activity missing from tab list"
    );
    ensure!(blocked.image != path.image, "missing activity mark");
    view.send(view.right, TerminalEvent::Program(ProgramStatus::default()))?;
    let cleared = view.frame("list-cleared")?;
    ensure!(
        cleared.image == path.image,
        "activity mark remained after clear"
    );

    Ok(())
}

fn click_and_drag(view: &mut Split<'_>) -> Result<()> {
    let first = view.state()?.tab;
    let other = view.new_tab("Second tab")?;
    view.cx.update(|cx| view.driver.publish_tabs(cx))?;
    let second = view.state()?.tab;
    let idle = view.frame("list-second")?;
    ensure!(second != first, "missing second tab");

    let start = row(view, FIRST)?;
    let end = row(view, SECOND)?;
    hover(view, start)?;
    let hovered = view.observe("list-hover")?;
    ensure!(idle.image != hovered.image, "cached tab did not hover");
    view.cx.advance_clock(Duration::from_millis(550));
    let tooltip = view.observe("list-tooltip")?;
    ensure!(
        tooltip.image != hovered.image,
        "cached tooltip did not open"
    );
    view.output(view.right, b"\x1b]7;file:///tmp/directory%20changed\x07")?;
    let moved = view.observe("list-tooltip-path")?;
    ensure!(
        moved.paints.tab_lists > 0 && moved.image != tooltip.image,
        "inactive tab ignored its reported directory"
    );
    view.output(view.right, b"\x1b]2;New program name\x07")?;
    let renamed = view.observe("list-rename")?;
    ensure!(
        renamed.paints.tab_lists > 0,
        "inactive rename did not reach the list"
    );

    down(view, start)?;
    view.output(other, b"\x1b]2;Updated title\x07")?;
    drop(view.observe("list-press")?);
    up(view, start)?;
    drop(view.frame("list-click")?);
    ensure!(
        view.state()?.tab == first,
        "metadata update lost a pending click"
    );
    view.cx.update(|cx| view.driver.publish_tabs(cx))?;

    down(view, start)?;
    for (name, position) in [
        ("list-lift", start + point(px(18.), px(0.))),
        ("list-drag", end),
    ] {
        view.dispatch(PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            ..MouseMoveEvent::default()
        }))?;
        drop(view.observe(name)?);
    }
    up(view, end)?;
    view.cx.update(|cx| view.driver.confirm_move(cx))?;
    drop(view.frame("list-drop")?);
    let state = view.state()?;
    ensure!(
        state.tab == first && state.index == 1,
        "drop moved the wrong tab"
    );

    Ok(())
}

fn filtering(view: &mut Split<'_>) -> Result<()> {
    let header = row(view, SESSION)?;
    hover(view, header)?;
    down(view, header)?;
    up(view, header)?;
    drop(view.frame("list-collapsed")?);
    ensure!(
        row(view, SECOND).is_err(),
        "collapsed session still lists tabs"
    );

    view.command(Builtin::FilterSidebar)?;
    for key in ["n", "e", "w"] {
        view.key(key)?;
    }
    let filtered = view.frame("list-filtered")?;
    ensure!(
        filtered.paints.tab_lists > 0,
        "filter did not reveal any tab"
    );
    ensure!(row(view, FIRST).is_ok(), "matching tab stayed hidden");
    view.key("escape")?;
    drop(view.frame("list-filter-closed")?);
    ensure!(row(view, SECOND).is_err(), "filter lost collapse state");

    let header = row(view, SESSION)?;
    down(view, header)?;
    up(view, header)?;
    drop(view.frame("list-expanded")?);
    ensure!(row(view, SECOND).is_ok(), "session failed to expand");

    Ok(())
}

fn scrolling(view: &mut Split<'_>) -> Result<()> {
    for n in 2..24 {
        view.new_tab(&format!("task {n:02}"))?;
    }
    let end = view.frame("list-many")?;
    let selected = FIRST + 23;
    let position = row(view, selected)?;
    ensure!(row(view, FIRST).is_err(), "expected clipped first row");
    let current = view.state()?.tab;
    view.dispatch(PlatformInput::Scroll(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(132.))),
        ..ScrollEvent::default()
    }))?;
    let wheel = view.frame("list-wheel")?;
    ensure!(wheel.image != end.image, "scroll ignored");
    ensure!(row(view, selected).is_err(), "manual scroll was undone");

    let focus = view.state()?.focus.context("last pane")?;
    view.output(focus, b"running")?;
    drop(view.frame("list-scrolled-update")?);
    ensure!(
        row(view, selected).is_err(),
        "output reset the manual scroll offset"
    );

    view.command(Builtin::PreviousTab)?;
    view.command(Builtin::NextTab)?;
    drop(view.frame("list-reveal")?);
    ensure!(
        view.state()?.tab == current && row(view, selected).is_ok(),
        "tab did not return to view"
    );
    Ok(())
}

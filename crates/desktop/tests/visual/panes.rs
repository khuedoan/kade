//! Check live split panes and the tab list against uncached reference frames.

mod cursor_effect;
mod fixture;
mod picker;
mod sidebar;

use anyhow::{Context as _, Result, ensure};
use fixture::Split;
use gpui::{
    HeadlessAppContext, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
    ScrollDelta, ScrollEvent, point, px,
};
use kade_config::commands::Direction;
use kade_desktop::scene::{self, Builtin, HostEvent, TerminalEvent};
use kade_protocol::api::window::SplitDirection;
use std::time::Duration;

pub(super) fn run(cx: &mut HeadlessAppContext) -> Result<()> {
    focused_preview(cx)?;
    let mut view = Split::try_new(cx)?;
    updates(&mut view)?;
    cursor_and_input(&mut view)?;
    images(&mut view)?;
    display(&mut view)?;
    pointer(&mut view)?;
    late_reply(&mut view)?;
    replace(&mut view)?;
    cursor_effect::run(cx)?;
    sidebar::run(cx)?;
    picker::run(cx)
}

fn focused_preview(cx: &mut HeadlessAppContext) -> Result<()> {
    let mut view = Split::try_new(cx)?;
    view.command(Builtin::TabOverview)?;
    let initial = view.observe("overview-split")?.image;
    view.output(view.left, b"\x1b[41m\x1b[2J")?;
    ensure!(
        view.observe("overview-hidden-output")?.image == initial,
        "the unfocused pane changed the preview"
    );
    view.output(view.right, b"\x1b[44m\x1b[2J")?;
    ensure!(
        view.observe("overview-focused-output")?.image != initial,
        "the focused pane did not update the preview"
    );
    Ok(())
}

fn updates(view: &mut Split<'_>) -> Result<()> {
    let initial = view.frame("idle")?;
    initial.only(&[])?;
    let idle = view.frame("idle-again")?;
    idle.only(&[])?;
    ensure!(idle.paints.tab_lists == 0, "idle rebuilt tab rows");
    ensure!(idle.image == initial.image, "idle changed pixels");

    // GPUI can refresh a whole window when the input modality first changes.
    view.type_and_echo("x")?;
    let first = view.frame("type-first")?;
    ensure!(first.image != idle.image, "missing first echo");

    view.type_and_echo("y")?;
    let typed = view.frame("type-next")?;
    typed.only(&[view.right])?;
    ensure!(typed.paints.tab_lists == 0, "typing rebuilt tab rows");
    ensure!(typed.image != first.image, "missing second echo");

    view.output(view.left, b"\x1b[1;1H\x1b[41m background output \x1b[0m")?;
    let inactive = view.frame("inactive")?;
    inactive.only(&[view.left])?;
    ensure!(
        inactive.paints.tab_lists == 0,
        "sibling output rebuilt tab rows"
    );
    ensure!(inactive.image != typed.image, "stale sibling");

    view.command(Builtin::Focus(Direction::Left))?;
    let focused = view.frame("focus-left")?;
    focused.only(&[view.left, view.right])?;
    ensure!(focused.image != inactive.image, "lost focus change");
    view.command(Builtin::Focus(Direction::Right))?;
    let restored = view.frame("focus-right")?;
    restored.only(&[view.left, view.right])?;
    ensure!(
        restored.image == inactive.image,
        "focus changed terminal content"
    );

    Ok(())
}

fn cursor_and_input(view: &mut Split<'_>) -> Result<()> {
    view.output(view.right, b"\x1b[5 q\x1b[?12h")?;
    let visible = view.frame("beam")?;
    view.cx.advance_clock(Duration::from_millis(500));
    let hidden = view.frame("blink-off")?;
    hidden.only(&[view.right])?;
    ensure!(hidden.image != visible.image, "cursor never hid");
    view.cx.advance_clock(Duration::from_millis(500));
    let restored = view.frame("blink-on")?;
    restored.only(&[view.right])?;
    ensure!(restored.image == visible.image, "cursor did not return");

    view.type_and_echo("z")?;
    let idle_key = view.frame("idle-key")?;
    idle_key.only(&[view.right])?;
    ensure!(
        idle_key.paints.tab_lists == 0,
        "key after idle rebuilt tab rows"
    );
    ensure!(idle_key.image != restored.image, "stale echo after idle");

    view.mark("に")?;
    let marked = view.frame("preedit")?;
    ensure!(marked.image != idle_key.image, "missing marked text");
    view.mark("日本")?;
    let changed = view.frame("preedit-change")?;
    changed.only(&[])?;
    ensure!(
        changed.image != marked.image,
        "stale marked text over retained grid"
    );
    view.mark("")?;
    let cleared = view.frame("preedit-cancel")?;
    ensure!(
        cleared.image == idle_key.image,
        "preedit persisted after cancel"
    );
    view.output(view.right, b"\x1b[4 q")?;
    let underline = view.frame("underline")?;
    ensure!(underline.image != cleared.image, "stale cursor shape");

    Ok(())
}

fn images(view: &mut Split<'_>) -> Result<()> {
    let image = concat!(
        "\x1b[H",
        "\x1b_Ga=T,q=2,f=32,i=1,s=1,v=1,c=8,r=4;/wAA/w==\x1b\\",
        "\x1b_Ga=f,q=2,f=32,i=1,s=1,v=1,z=180;AAD//w==\x1b\\",
        "\x1b_Ga=a,q=2,i=1,r=1,z=180\x1b\\",
        "\x1b_Ga=a,q=2,i=1,s=3\x1b\\",
    );
    view.output(view.right, image.as_bytes())?;
    let red = view.frame("image-red")?;
    red.only(&[view.right])?;
    ensure!(
        red.image.pixels().any(|pixel| pixel.0[..3] == [255, 0, 0]),
        "red image absent"
    );
    view.cx.advance_clock(Duration::from_millis(180));
    let blue = view.frame("image-blue")?;
    blue.only(&[view.right])?;
    ensure!(
        blue.image.pixels().any(|pixel| pixel.0[..3] == [0, 0, 255]),
        "image did not advance"
    );
    view.output(view.right, b"\x1b_Ga=a,q=2,i=1,s=1\x1b\\")?;

    Ok(())
}

fn display(view: &mut Split<'_>) -> Result<()> {
    view.scale(1.25);
    let display = view.frame("scale")?;
    ensure!(
        display.paints.panes.len() == 2,
        "one pane ignored device scale"
    );
    view.cx
        .update(|cx| scene::configure("return {theme={mode='light'}}", cx))?;
    let light = view.frame("light")?;
    ensure!(light.image != display.image, "theme unchanged");
    view.cx
        .update(|cx| scene::configure("return {theme={mode='dark'}}", cx))?;
    let dark = view.frame("dark")?;
    ensure!(dark.image == display.image, "dark theme did not return");

    view.command(Builtin::FloatOrDockPane)?;
    let floating = view.frame("float")?;
    ensure!(
        view.state()?.panes.iter().any(|p| p.floating),
        "pane did not float"
    );
    ensure!(floating.image != dark.image, "floating pane stayed tiled");
    view.command(Builtin::FloatOrDockPane)?;
    let docked = view.frame("dock")?;
    ensure!(
        !view.state()?.panes.iter().any(|p| p.floating),
        "pane did not dock"
    );
    ensure!(docked.image != floating.image, "tile still floating");

    Ok(())
}

fn late_reply(view: &mut Split<'_>) -> Result<()> {
    for pane in view.state()?.panes {
        view.send(
            pane.id,
            TerminalEvent::Resized(pane.grid.try_into().expect("valid grid")),
        )?;
        view.output(pane.id, b"\x1b[?1049h\x1b[Heditor")?;
    }
    drop(view.frame("editors")?);
    view.command(Builtin::ZoomOrRestorePane)?;
    let zoomed = view.frame("zoom")?;
    let zoom = view.state()?;
    ensure!(zoom.zoomed && zoom.panes.len() == 1, "editor did not zoom");
    let grid = zoom.panes[0].grid;
    view.cx.advance_clock(Duration::from_millis(19));
    let pending = view.frame("at-19ms")?;
    ensure!(
        pending.image == zoomed.image,
        "editor changed before the resize reply"
    );
    view.cx.advance_clock(Duration::from_millis(1));
    drop(view.frame("at-20ms")?);

    view.send(
        view.right,
        TerminalEvent::Resized(grid.try_into().expect("valid grid")),
    )?;
    view.output(view.right, b"\x1b[H\x1b[42m resized \x1b[0m")?;
    let reply = view.frame("resize-reply")?;
    ensure!(reply.image != zoomed.image, "stale terminal after resize");
    view.command(Builtin::ZoomOrRestorePane)?;
    view.cx.advance_clock(Duration::from_millis(22));
    drop(view.frame("restore")?);

    Ok(())
}

fn replace(view: &mut Split<'_>) -> Result<()> {
    view.send(view.right, TerminalEvent::Exited)?;
    let closed = view.frame("closed")?;
    ensure!(view.state()?.panes.len() == 1, "pane stayed open");
    ensure!(
        !closed.paints.panes.contains_key(&view.right),
        "closed pane still painted"
    );
    view.command(Builtin::Split(SplitDirection::Right))?;
    let replacement = view.state()?.focus.context("new pane")?;
    ensure!(replacement != view.right, "new pane reused an identity");
    view.cx
        .update(|cx| view.driver.apply(replacement, HostEvent::Ready, cx))?;
    view.output(replacement, b"NEW PANE")?;
    let opened = view.frame("replacement")?;
    ensure!(
        opened.paints.panes.contains_key(&replacement),
        "replacement did not paint"
    );

    Ok(())
}

fn pointer(view: &mut Split<'_>) -> Result<()> {
    let viewport = view
        .state()?
        .panes
        .iter()
        .find(|pane| pane.id == view.right)
        .and_then(|pane| pane.terminal)
        .context("terminal hitbox")?;
    let start = point(viewport.left() + px(4.), viewport.center().y);
    let end = start + point(px(120.), px(0.));

    view.dispatch(PlatformInput::MouseMove(MouseMoveEvent {
        position: start,
        ..MouseMoveEvent::default()
    }))?;
    let hover = view.frame("hover")?;
    view.dispatch(PlatformInput::MouseDown(MouseDownEvent {
        button: MouseButton::Left,
        click_count: 1,
        position: start,
        ..MouseDownEvent::default()
    }))?;
    view.dispatch(PlatformInput::MouseMove(MouseMoveEvent {
        position: end,
        pressed_button: Some(MouseButton::Left),
        ..MouseMoveEvent::default()
    }))?;
    let selected = view.frame("selecting")?;
    ensure!(hover.image != selected.image, "drag did not select text");
    view.dispatch(PlatformInput::MouseUp(MouseUpEvent {
        button: MouseButton::Left,
        click_count: 1,
        position: end,
        ..MouseUpEvent::default()
    }))?;
    let released = view.frame("selected")?;
    ensure!(
        selected.image == released.image,
        "selection vanished on release"
    );

    for (lines, name) in [(3., "scroll-up"), (-3., "scroll-back")] {
        view.dispatch(PlatformInput::Scroll(ScrollEvent {
            position: end,
            delta: ScrollDelta::Lines(point(0., lines)),
            ..ScrollEvent::default()
        }))?;
        let frame = view.frame(name)?;
        let (top, bottom) = view
            .cx
            .update(|cx| view.driver.scroll_position(view.right, cx))?;
        ensure!(
            bottom > 0 && (top == bottom) == (lines < 0.),
            "wrong scroll position at {name}"
        );
        ensure!(
            frame.paints.panes.contains_key(&view.right),
            "missing redraw at {name}"
        );
    }
    Ok(())
}

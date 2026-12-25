//! Exercise production preview caching and compare against a new snapshot each time.

mod fixture;

use self::fixture::{Overview, Tab};
use anyhow::{Result, ensure};
use gpui::HeadlessAppContext;
use kade_desktop::scene::{self, Builtin, HostEvent, TerminalEvent};
use std::time::Duration;

pub(super) fn run(cx: &mut HeadlessAppContext) -> Result<()> {
    let mut view = Overview::try_new(cx)?;
    let first = view.tabs[0];
    let active = view.tabs[15];

    updates(&mut view, first, active)?;
    keyboard(&mut view)?;
    display(&mut view, first)?;
    animation(&mut view, first)?;
    drag(&mut view, first)?;
    replace(&mut view, first)
}

fn updates(view: &mut Overview<'_>, first: Tab, active: Tab) -> Result<()> {
    let initial = view.frame("initial")?;
    initial.only(&view.tabs)?;
    let idle = view.frame("idle")?;
    idle.only(&[])?;
    ensure!(idle.image == initial.image, "idle changed pixels");

    view.output(first, b"\x1b[1;1H\x1b[41m background output \x1b[0m")?;
    let changed = view.frame("inactive")?;
    changed.only(&[first])?;
    ensure!(changed.image != initial.image, "silent background output");

    view.output(active, b"\x1b[1;1H\x1b[44m active output \x1b[0m")?;
    let output = view.frame("active")?;
    output.only(&[active])?;
    ensure!(output.image != changed.image, "silent active output");

    // Switching input modality can invalidate the whole GPUI window.
    view.key("left")?;
    ensure!(
        view.frame("move")?.image != output.image,
        "selection did not move"
    );
    ensure!(
        view.active()?.key == active.key,
        "navigation changed the active tab"
    );

    Ok(())
}

fn keyboard(view: &mut Overview<'_>) -> Result<()> {
    view.key("right")?;
    view.frame("next")?.only(&[])?;
    view.key("left")?;
    view.frame("previous")?.only(&[])?;
    view.key("space")?;
    view.frame("mark")?.only(&[])?;
    view.key("alt-left")?;
    view.cx.update(|cx| view.driver.confirm_move(cx))?;
    view.frame("reorder")?
        .only(&[view.tabs[13], view.tabs[14]])?;

    view.key("enter")?;
    drop(view.draw()?);
    let selected = view.in_window(|driver, win, cx| driver.state(win, cx))?;
    ensure!(
        selected.tab == view.tabs[14].key
            && selected.focus == Some(view.tabs[14].pane)
            && selected.index == 13,
        "incorrect tab moved"
    );

    view.key("ctrl-shift-f")?;
    view.key("t")?;
    let state = view.in_window(|driver, win, cx| driver.state(win, cx))?;
    ensure!(state.find.as_deref() == Some("t"), "Find lost input");
    view.key("escape")?;
    view.command(Builtin::TabOverview)?;
    view.frame("reopened")?.only(&view.tabs)?;

    Ok(())
}

fn display(view: &mut Overview<'_>, first: Tab) -> Result<()> {
    for (scale, name) in [(1.25, "scale"), (1.5, "scale-150"), (2., "scale-200")] {
        view.resize(1320., 840., scale)?;
        view.frame(name)?.only(&view.tabs)?;
    }

    view.resize(690., 480., 1.)?;
    let short = view.frame("short")?;
    ensure!(!short.visible(first), "first preview should be offscreen");

    view.wheel_down()?;
    let scrolled = view.frame("wheel")?;
    ensure!(
        scrolled.image != short.image && !scrolled.visible(first),
        "manual scroll failed"
    );

    view.output(first, b"\x1b[2;1H\x1b[42m updated offscreen \x1b[0m")?;
    let hidden = view.frame("hidden")?;
    hidden.only(&[])?;
    ensure!(
        hidden.image == scrolled.image,
        "hidden output changed the viewport"
    );

    view.key("home")?;
    let shown = view.frame("reveal")?;
    ensure!(shown.visible(first), "lost first preview after scrolling");
    let has_update = view.cx.update(|cx| {
        view.driver
            .screen(first.pane, cx)
            .is_some_and(|screen| screen.grid_text().contains("updated offscreen"))
    });
    ensure!(has_update, "lost hidden output");

    view.cx
        .update(|cx| scene::configure("return {theme={mode='light'}}", cx))?;
    let light = view.frame("light")?;
    ensure!(light.image != shown.image, "theme did not change");

    view.cx
        .update(|cx| scene::configure("return {theme={mode='dark'}}", cx))?;
    let dark = view.frame("dark")?;
    ensure!(dark.image == shown.image, "theme did not revert");

    Ok(())
}

fn animation(view: &mut Overview<'_>, first: Tab) -> Result<()> {
    let image = concat!(
        "\x1b[2J\x1b[H",
        "\x1b_Ga=T,q=2,f=32,i=1,s=1,v=1,c=24,r=9;/wAA/w==\x1b\\",
        "\x1b_Ga=f,q=2,f=32,i=1,s=1,v=1,z=180;AAD//w==\x1b\\",
        "\x1b_Ga=a,q=2,i=1,r=1,z=180\x1b\\",
        "\x1b_Ga=a,q=2,i=1,s=3\x1b\\",
    );
    view.output(first, image.as_bytes())?;
    let red = view.frame("image")?;
    red.only(&[first])?;
    ensure!(red.color([255, 0, 0]), "missing red image");

    view.cx.advance_clock(Duration::from_millis(180));
    let blue = view.frame("tick")?;
    blue.only(&[first])?;
    ensure!(blue.color([0, 0, 255]), "timed image did not advance");

    view.key("end")?;
    ensure!(
        !view.frame("end")?.visible(first),
        "image still visible at end"
    );
    view.cx.advance_clock(Duration::from_millis(240));
    view.frame("hidden-tick")?.only(&[])?;

    view.key("home")?;
    let returned = view.frame("return")?;
    view.cx.advance_clock(Duration::from_millis(185));
    let resumed = view.frame("return-tick")?;
    resumed.only(&[first])?;
    ensure!(returned.image != resumed.image, "animation did not resume");

    view.output(first, b"\x1b_Ga=a,q=2,i=1,s=1\x1b\\")?;
    drop(view.frame("stopped")?);

    Ok(())
}

fn drag(view: &mut Overview<'_>, first: Tab) -> Result<()> {
    view.resize(1320., 840., 1.)?;
    drop(view.frame("before-drag")?);

    view.key("space")?;
    drop(view.frame("drag-selection")?);
    view.drag_first_card()?;
    view.cx.update(|cx| view.driver.confirm_move(cx))?;
    drop(view.frame("dropped")?);

    view.key("enter")?;
    drop(view.draw()?);
    let state = view.in_window(|driver, win, cx| driver.state(win, cx))?;
    ensure!(
        state.tab == first.key && state.index == 1,
        "drop lost the selected tab"
    );

    view.command(Builtin::TabOverview)?;
    view.frame("after-drag")?.only(&view.tabs)?;

    Ok(())
}

fn replace(view: &mut Overview<'_>, first: Tab) -> Result<()> {
    let exited = HostEvent::Terminal(TerminalEvent::Exited);
    view.cx
        .update(|cx| view.driver.apply(first.pane, exited, cx))?;
    let after = view.in_window(|driver, win, cx| driver.state(win, cx))?;
    ensure!(after.tabs == 15, "closed terminal left a tab behind");
    if after.overview {
        ensure!(
            !view.frame("close")?.visible(first),
            "closed preview retained"
        );
        view.key("escape")?;
    }

    view.command(Builtin::NewTab)?;
    let replacement = view.active()?;
    ensure!(
        replacement.key != first.key,
        "closed tab identity was reused"
    );
    view.populate(replacement, 16)?;
    view.tabs.push(replacement);
    view.command(Builtin::TabOverview)?;

    let fresh = view.frame("new-tab")?;
    ensure!(
        fresh.visible(replacement) && !fresh.visible(first),
        "replacement preview missing"
    );

    Ok(())
}

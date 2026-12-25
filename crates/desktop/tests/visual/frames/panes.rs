//! Check terminal ink and controls through reversible actions and late PTY replies.

use super::desktop::Pointer;
use super::{Desktop, Report};
use anyhow::{Context as _, Result, ensure};
use gpui::{DevicePixels, Point, point, px};
use image::math::Rect;
use image::{RgbaImage, imageops};
use kade_client::PaneId;
use kade_desktop::scene::{Builtin, GridSize, HostEvent, Input, State};
use kade_protocol::api::window::SplitDirection;

const LEFT: &str = "\x1b[?25l\x1b[2J\x1b[4;3H\x1b[48;2;197;35;91m  LEFT  \x1b[0m";
const RIGHT: &str = "\x1b[?25l\x1b[2J\x1b[4;3H\x1b[48;2;20;151;200m  RIGHT  \x1b[0m";

pub(super) fn check(desk: &mut Desktop, report: &mut Report) -> Result<()> {
    let first = desk.focus()?;
    desk.output(first, LEFT)?;
    let idle = report.still(desk, "idle", 2)?;
    report.save("initial", &idle)?;
    cursor(desk, report, first, &idle)?;
    super::desktop::fill_atlas(desk)?;
    ensure!(
        report.still(desk, "atlas-full", 2)? == idle,
        "atlas rollover changed pixels"
    );

    super::desktop::recover_atlas(desk)?;
    ensure!(
        report.still(desk, "atlas-evicted", 2)? == idle,
        "glyph eviction changed pixels"
    );

    desk.key("alt-enter")?;
    let second = desk.focus()?;
    ensure!(first != second, "split kept the first terminal focused");
    let waiting = report.still(desk, "opening", 2)?;
    report.save("waiting", &waiting)?;
    desk.reply(second, HostEvent::Ready)?;
    let ready = report.still(desk, "ready", 1)?;
    report.save("ready", &ready)?;

    check_ready(&waiting, &ready, desk.scale)?;
    desk.cx.update(|cx| desk.driver.confirm_layout(cx))?;
    desk.output(second, RIGHT)?;
    let split = report.still(desk, "split", 2)?;
    report.save("split", &split)?;
    ensure!(split != waiting, "missing new terminal content");

    desk.key(super::ZOOM)?;
    let zoom = report.still(desk, "zoom", 7)?;
    let enlarged = desk.state()?;
    ensure!(
        enlarged.zoomed && enlarged.panes.len() == 1 && zoom != split,
        "zoom ignored"
    );
    report.save("zoom", &zoom)?;

    desk.key(super::ZOOM)?;
    let restored = report.still(desk, "restore", 7)?;
    report.save("restored", &restored)?;
    ensure!(restored == split, "zoom did not restore the split");

    desk.command(Builtin::FloatOrDockPane)?;
    let float = report.still(desk, "float", 7)?;
    ensure!(
        desk.state()?
            .panes
            .iter()
            .any(|p| p.floating && p.id == second)
            && float != split,
        "missing floating terminal"
    );
    report.save("float", &float)?;

    desk.command(Builtin::FloatOrDockPane)?;
    let docked = report.still(desk, "dock", 7)?;
    report.save("docked", &docked)?;
    ensure!(docked == split, "dock did not restore the split");

    drag(desk, report, second)?;
    find(desk, report)?;
    let last = report.still(desk, "idle-after-find", 3)?;
    report.save("final", &last)
}

pub(super) fn check_ready(waiting: &RgbaImage, ready: &RgbaImage, scale: f32) -> Result<()> {
    ensure!(
        waiting.dimensions() == ready.dimensions(),
        "window resized on Ready"
    );
    let width = ready.width();
    let offset = gpui::size(px(48.), px(44.)).to_device_pixels(scale);
    let x0 = width - u32::from(offset.width);
    let y1 = u32::from(offset.height);
    let paper = ready.get_pixel(x0, y1 / 2).0;
    let ink = |color: [u8; 4]| {
        color
            .into_iter()
            .zip(paper)
            .map(|(c, b)| c.abs_diff(b))
            .max()
            .unwrap_or(0)
    };
    for ((x, y, a), b) in waiting.enumerate_pixels().zip(ready.pixels()) {
        if a != b {
            ensure!(
                x >= x0 && y < y1 && ink(a.0) <= ink(b.0),
                "placeholder or control moved on Ready at ({x},{y})"
            );
        }
    }
    Ok(())
}

fn cursor(desk: &mut Desktop, report: &mut Report, pane: PaneId, hidden: &RgbaImage) -> Result<()> {
    check_cursor(hidden, |style, code| {
        desk.output(pane, &format!("\x1b[?25h\x1b[{code} q"))?;
        let shown = report.still(desk, style, 1)?;
        report.save(style, &shown)?;
        Ok(shown)
    })?;

    desk.output(pane, "\x1b[?25l")?;
    ensure!(
        report.still(desk, "hide-cursor", 1)? == *hidden,
        "cursor did not disappear"
    );
    Ok(())
}

pub(super) fn check_cursor(
    hidden: &RgbaImage,
    mut draw: impl FnMut(&str, u8) -> Result<RgbaImage>,
) -> Result<()> {
    let mut show = |style: &str, code: u8| -> Result<Rect> {
        let shown = draw(style, code)?;
        let (rect, pixels) =
            changed_area(hidden, &shown).with_context(|| format!("missing {style} cursor"))?;
        ensure!(
            pixels == rect.width * rect.height,
            "incomplete cursor {rect:?}"
        );
        Ok(rect)
    };

    let block = show("block", 2)?;
    let bar = show("bar", 6)?;
    let underline = show("underline", 4)?;
    ensure!(
        block.width > 2 && block.height > block.width,
        "bad block {block:?}"
    );
    ensure!(
        bar == Rect { width: 1, ..block },
        "bar {bar:?} does not fit {block:?}"
    );

    let bottom = Rect {
        y: block.y + block.height - 2,
        height: 2,
        ..block
    };
    ensure!(
        underline == bottom,
        "underline {underline:?} does not fit {block:?}"
    );

    Ok(())
}

fn changed_area(hidden: &RgbaImage, shown: &RgbaImage) -> Result<(Rect, u32)> {
    ensure!(
        hidden.dimensions() == shown.dimensions(),
        "window dimensions changed"
    );
    let mut count = 0;
    let (mut left, mut top) = hidden.dimensions();
    let (mut right, mut bottom) = (0, 0);
    for ((x, y, before), after) in hidden.enumerate_pixels().zip(shown.pixels()) {
        if before != after {
            count += 1;
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    ensure!(right > left && bottom > top, "no pixels changed");
    let rect = Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    };
    Ok((rect, count))
}

fn tile_pair(state: &State) -> Result<i32> {
    let [left, right] = &state.panes[..] else {
        anyhow::bail!("expected two visible panes")
    };
    ensure!(
        left.tile.right == right.tile.left,
        "overlap or gap at the divider"
    );
    Ok(left.tile.right)
}

fn terminal_origin(state: &State, scale: f32) -> Result<Point<DevicePixels>> {
    Ok(state.panes[1]
        .terminal
        .context("terminal not laid out")?
        .to_device_pixels(scale)
        .origin)
}

fn terminal(image: &RgbaImage, origin: Point<DevicePixels>) -> Result<RgbaImage> {
    let x = u32::try_from(origin.x.0)?;
    let y = u32::try_from(origin.y.0)?;
    let (w, h) = (192, 180);
    ensure!(
        x + w <= image.width() && y + h <= image.height(),
        "terminal left the window"
    );
    Ok(imageops::crop_imm(image, x, y, w, h).to_image())
}

fn drag(desk: &mut Desktop, report: &mut Report, second: PaneId) -> Result<()> {
    let initial = desk.state()?;
    let origin = tile_pair(&initial)?;
    let x = f32::from(i16::try_from(initial.sidebar_width + origin)?);
    let position = |delta: i16| point(px(x + f32::from(delta)), px(224.));

    desk.pointer(Pointer::Hover, position(0))?;
    let before = report.still(desk, "hover", 1)?;
    report.save("hover", &before)?;
    let start = terminal_origin(&initial, desk.scale)?;
    let content = terminal(&before, start)?;
    ensure!(
        content.pixels().any(|p| p.0[..3] == [20, 151, 200]),
        "missing right marker"
    );
    desk.pointer(Pointer::Grab, position(0))?;
    drop(report.still(desk, "grab", 1)?);
    drop(desk.drain(second)?);

    for (label, delta) in [
        ("move", 32),
        ("continue", 64),
        ("reverse", 32),
        ("center", 0),
    ] {
        desk.pointer(Pointer::Drag, position(delta))?;
        let moved = report.still(desk, label, 1)?;
        report.save(label, &moved)?;
        let state = desk.state()?;
        ensure!(
            tile_pair(&state)? == origin + i32::from(delta),
            "{label} lagged the pointer"
        );
        let dx = gpui::size(px(f32::from(delta)), px(0.))
            .to_device_pixels(desk.scale)
            .width;
        let destination = point(start.x + dx, start.y);
        ensure!(
            terminal_origin(&state, desk.scale)? == destination,
            "{label} did not move by {dx:?} device pixels"
        );
        ensure!(
            terminal(&moved, destination)? == content,
            "{label} changed terminal ink"
        );
        ensure!(
            desk.drain(second)?
                .iter()
                .any(|input| matches!(input, Input::Fit(size) if GridSize::from(*size) == state.panes[1].grid)),
            "{label} did not resize the PTY"
        );
    }

    desk.pointer(Pointer::Release, position(0))?;
    let after = report.still(desk, "release", 7)?;
    ensure!(
        tile_pair(&desk.state()?)? == origin && after == before,
        "divider jumped on release"
    );
    report.save("release", &after)
}

fn find(desk: &mut Desktop, report: &mut Report) -> Result<()> {
    desk.command(Builtin::Split(SplitDirection::Right))?;
    let next = desk.focus()?;
    desk.reply(next, HostEvent::Ready)?;
    desk.cx.update(|cx| desk.driver.confirm_layout(cx))?;
    let after_split = report.still(desk, "narrow", 1)?;

    desk.pointer(Pointer::Hover, point(px(980.), px(224.)))?;
    let narrow = report.still(desk, "hover-selected", 1)?;
    {
        let (area, _) = changed_area(&after_split, &narrow)?;
        let scale = |value: u32| narrow.width() * value / 1136;
        ensure!(
            area.x >= scale(796)
                && area.x + area.width <= scale(830)
                && area.y >= scale(12)
                && area.y + area.height <= scale(38),
            "unexpected hover shift at {area:?}"
        );
    }

    desk.key("ctrl-shift-f")?;
    let opened = report.still(desk, "find", 3)?;
    ensure!(
        desk.state()?.find.as_deref() == Some(""),
        "Find did not open"
    );
    report.save("find", &opened)?;
    check_find(&opened, &narrow)?;

    let mut edit = |key: &'static str, query: &str| -> Result<RgbaImage> {
        desk.key(key)?;
        let changed = report.still(desk, key, 1)?;
        ensure!(
            desk.state()?.find.as_deref() == Some(query) && changed != opened,
            "lost input {key}"
        );
        Ok(changed)
    };

    let first = edit("r", "r")?;
    ensure!(
        edit("e", "re")? != first,
        "the second character did not appear"
    );
    ensure!(
        edit("backspace", "r")? == first,
        "Backspace did not restore the query"
    );

    desk.key("escape")?;
    let closed = report.still(desk, "dismiss", 3)?;
    ensure!(desk.state()?.find.is_none(), "Find remained open");
    ensure!(closed == narrow, "Find did not restore the narrow pane");
    Ok(())
}

pub(super) fn check_find(opened: &RgbaImage, closed: &RgbaImage) -> Result<()> {
    let (area, _) = changed_area(closed, opened).context("no visible Find field")?;

    let scaled = |px: u32| opened.width() * px / 1136;
    let within_pane =
        area.x >= scaled(832) && area.y >= scaled(40) && area.y + area.height <= scaled(96);
    let spans_field = area.x <= scaled(864) && area.x + area.width > scaled(1104);
    ensure!(
        within_pane && spans_field,
        "unexpected Find changes at {area:?}"
    );
    Ok(())
}

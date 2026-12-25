use super::fixture::Split;
use anyhow::{Result, ensure};
use gpui::HeadlessAppContext;
use kade_desktop::scene;
use std::time::Duration;

const MOVE_TO_TRAILING_CELL: &[u8] = b"\x1b[3;7H";

fn configure(view: &mut Split<'_>, effect: &str, motion: &str) -> Result<()> {
    let source = format!(
        "return {{theme={{mode='dark'}}, terminal={{cursor_effect='{effect}', cursor_effect_motion='{motion}'}}}}"
    );
    view.cx.update(|cx| scene::configure(&source, cx))
}

pub(super) fn run(cx: &mut HeadlessAppContext) -> Result<()> {
    let mut view = Split::try_new(cx)?;
    view.output(view.right, "\x1b[2J\x1b[2 q\x1b[3;6H界\x1b[3;3H".as_bytes())?;
    configure(&mut view, "trail", "animated")?;
    drop(view.observe("cursor-effect-anchor")?);

    view.output(view.right, MOVE_TO_TRAILING_CELL)?;
    let moving = view.frame("cursor-effect-start")?;

    view.cx.advance_clock(Duration::from_millis(90));
    ensure!(
        view.in_window(|_, window, cx| window.simulate_next_frame(cx))? > 0,
        "trail did not request a frame"
    );
    let halfway = view.observe("cursor-effect-halfway")?;
    halfway.only(&[])?;
    ensure!(moving.image != halfway.image, "trail did not fade");

    view.cx.advance_clock(Duration::from_millis(90));
    ensure!(
        view.in_window(|_, window, cx| window.simulate_next_frame(cx))? > 0,
        "trail did not request its final frame"
    );
    let settled = view.observe("cursor-effect-settled")?;
    settled.only(&[])?;
    ensure!(halfway.image != settled.image, "trail did not clear");
    ensure!(
        view.in_window(|_, window, cx| window.simulate_next_frame(cx))? == 0,
        "a settled trail requested another frame"
    );

    configure(&mut view, "off", "animated")?;
    let plain = view.observe("cursor-effect-off")?;
    ensure!(
        settled.image == plain.image,
        "effect changed the wide block caret"
    );

    stationary(&mut view)?;
    visibility(&mut view)
}

fn stationary(view: &mut Split<'_>) -> Result<()> {
    for (motion, reduce_motion) in [("static", false), ("animated", true)] {
        configure(view, "trail", motion)?;
        view.cx.update(|cx| cx.set_reduce_motion(reduce_motion));
        view.output(view.right, b"\x1b[3;3H")?;
        drop(view.observe("cursor-effect-static-anchor")?);
        view.output(view.right, MOVE_TO_TRAILING_CELL)?;
        let still = view.observe("cursor-effect-static-move")?;
        configure(view, "off", motion)?;
        let plain = view.observe("cursor-effect-static-off")?;
        ensure!(
            still.image == plain.image,
            "motion appeared in the static form"
        );
    }
    view.cx.update(|cx| cx.set_reduce_motion(false));
    Ok(())
}

fn visibility(view: &mut Split<'_>) -> Result<()> {
    configure(view, "glow", "static")?;
    let glow = view.observe("cursor-effect-glow")?;
    configure(view, "off", "static")?;
    let plain = view.observe("cursor-effect-glow-off")?;
    ensure!(glow.image != plain.image, "glow did not paint");

    view.mark("日本")?;
    let marked = view.observe("cursor-effect-ime-off")?;
    configure(view, "glow", "animated")?;
    let with_glow = view.observe("cursor-effect-ime-glow")?;
    ensure!(
        marked.image == with_glow.image,
        "glow painted during composition"
    );

    view.mark("")?;
    let restored = view.observe("cursor-effect-ime-closed")?;
    ensure!(
        glow.image == restored.image,
        "glow did not return after composition"
    );

    view.output(view.right, b"\x1b[?25l")?;
    let hidden = view.observe("cursor-effect-hidden-glow")?;
    configure(view, "off", "animated")?;
    let hidden_plain = view.observe("cursor-effect-hidden-off")?;
    ensure!(
        hidden.image == hidden_plain.image,
        "glow painted a hidden cursor"
    );
    Ok(())
}

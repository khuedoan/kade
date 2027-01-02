//! Keep local actions visible while the host processes an edit or replay.

use super::{Desktop, Report};
use anyhow::{Context as _, Result, ensure};
use image::{RgbaImage, imageops};
use kade_app::scene::{GridSize, HostEvent, Input, TerminalEvent};
use kade_client::PaneId;
use kade_protocol::terminal::{KeyAction, SnapshotMarker};
use std::time::Duration;

pub(super) fn check(desk: &mut Desktop, report: &mut Report) -> Result<()> {
    let pane = desk.focus()?;
    let initial = desk
        .state()?
        .panes
        .into_iter()
        .find(|p| p.id == pane)
        .context("missing focused pane")?;
    desk.reply(
        pane,
        HostEvent::Terminal(TerminalEvent::Resized(
            initial.grid.try_into().expect("valid grid"),
        )),
    )?;
    desk.output(pane, "\x1b[?1049h\x1b[?25l\x1b[3;3Hbefore resize")?;
    drop(report.still(desk, "editor", 1)?);
    for delay in [19, 20, 21] {
        resize(desk, report, pane, delay)?;
    }

    desk.output(pane, "\x1b[?1049l\x1b[?25l")?;
    drop(report.still(desk, "prompt", 2)?);
    for delay in [50, 100, 200, 300] {
        for mode in [Mode::Live, Mode::Replay] {
            round_trip(desk, report, pane, mode, Duration::from_millis(delay))?;
        }
    }
    Ok(())
}

fn resize(desk: &mut Desktop, report: &mut Report, pane: PaneId, delay: u64) -> Result<()> {
    let view = desk.state()?;
    let old = view
        .panes
        .iter()
        .find(|p| p.id == pane)
        .context("missing editor")?
        .grid;
    drop(desk.drain(pane)?);

    desk.key(super::ZOOM)?;
    let requested = desk
        .drain(pane)?
        .into_iter()
        .find_map(|input| match input {
            Input::Fit(size) => Some(GridSize::from(size)),
            _ => None,
        })
        .context("zoom sent no editor size")?;
    ensure!(requested != old, "zoom repeated the previous editor size");
    desk.reply(
        pane,
        HostEvent::Terminal(TerminalEvent::Resized(
            requested.try_into().expect("valid grid"),
        )),
    )?;

    let held = desk.draw()?;
    let name = format!("resize-{delay}");
    let start = desk.cx.background_executor().now();
    for at in [19, 20, 21].into_iter().take_while(|&at| at <= delay) {
        let elapsed = desk.cx.background_executor().now() - start;
        let target = Duration::from_millis(at);
        ensure!(elapsed < target, "{name} missed the {at} ms checkpoint");
        report.hold(desk, &name, &held, elapsed..target)?;

        let state = desk.state()?;
        let editor = state
            .panes
            .iter()
            .find(|p| p.id == pane)
            .context("editor disappeared")?;
        let expected = if at < 20 { old } else { requested };
        ensure!(
            editor.frame_grid == Some(expected),
            "{name} at {at} ms expected {expected:?} got {:?}",
            editor.frame_grid
        );
    }

    desk.output(pane, &format!("\x1b[2J\x1b[3;3Hreply-{delay}"))?;
    let painted = report.still(desk, &format!("{name}-reply"), 3)?;
    ensure!(
        held != painted,
        "{name} kept the old editor image after the reply"
    );
    report.save(&name, &painted)
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    Live,
    Replay,
}

fn round_trip(
    desk: &mut Desktop,
    report: &mut Report,
    pane: PaneId,
    mode: Mode,
    delay: Duration,
) -> Result<()> {
    let label = format!("{mode:?}-{}", delay.as_millis());
    let start = desk.cx.background_executor().now();
    desk.key("x")?;
    ensure!(
        desk.drain(pane)?
            .iter()
            .any(|input| input.key_event().is_some_and(
                |event| event.action == KeyAction::Press && event.text.as_deref() == Some("x")
            )),
        "{label} lost the input"
    );

    let before = desk.draw()?;
    desk.key("ctrl-shift-f")?;
    let opened = desk.draw()?;
    ensure!(
        opened != before && desk.state()?.find.as_deref() == Some(""),
        "{label} Find did not open before the reply"
    );
    report.hold(
        desk,
        &format!("{label}-outbound"),
        &opened,
        Duration::ZERO..delay,
    )?;

    desk.key("j")?;
    let editing = desk.draw()?;
    ensure!(
        editing != opened && desk.state()?.find.as_deref() == Some("j"),
        "{label} lost local feedback"
    );
    report.hold(
        desk,
        &format!("{label}-inbound"),
        &editing,
        delay..delay * 2,
    )?;

    let elapsed = desk.cx.background_executor().now() - start;
    ensure!(
        elapsed == delay * 2,
        "{label} expected symmetric one-way delays, measured {elapsed:?}"
    );
    println!(
        "{label} simulated client to host {delay:?}, host to client {delay:?}, round trip {elapsed:?}"
    );

    let body = format!("\x1b[?25l\x1b[2J\x1b[6;2H{label}");
    let event = if matches!(mode, Mode::Replay) {
        desk.reply(pane, HostEvent::Reconnecting)?;
        desk.reply(pane, HostEvent::Terminal(TerminalEvent::Reset))?;
        desk.reply(
            pane,
            HostEvent::Terminal(TerminalEvent::Replay(body.into_bytes())),
        )?;
        // Reset restarts Find. Its first draw can show "Searching…" while the
        // terminal must still show the previous snapshot.
        ensure!(
            terminal_rows(&editing) == terminal_rows(&desk.draw()?),
            "{label} exposed partial replay on the first draw"
        );
        let loading = report.still(desk, &format!("{label}-partial"), 1)?;
        report.save(&format!("{label}-partial"), &loading)?;
        ensure!(
            terminal_rows(&editing) == terminal_rows(&loading),
            "{label} changed the visible terminal before ReplayReady"
        );
        TerminalEvent::Snapshot(SnapshotMarker::ReplayReady, Vec::new())
    } else {
        TerminalEvent::Output(body.into_bytes())
    };

    desk.cx
        .update(|cx| desk.driver.enqueue(pane, HostEvent::Terminal(event), cx))?;
    desk.cx.run_until_parked();
    let result = report.still(desk, &label, 2)?;
    let frame = desk
        .cx
        .update(|cx| desk.driver.screen(pane, cx))
        .context("no host image")?;
    ensure!(
        terminal_rows(&result) != terminal_rows(&editing) && frame.grid_text().contains(&label),
        "{label} still shows the previous reply"
    );
    let acks = desk
        .drain(pane)?
        .iter()
        .filter(|input| matches!(input, Input::SnapshotApplied))
        .count();
    ensure!(
        acks == usize::from(matches!(mode, Mode::Replay)),
        "{label} sent {acks} replay acknowledgements"
    );

    report.save(&label, &result)?;
    desk.key("escape")?;
    drop(report.still(desk, "resume", 1)?);
    Ok(())
}

fn terminal_rows(image: &RgbaImage) -> RgbaImage {
    imageops::crop_imm(image, 0, 64, image.width(), image.height() - 128).to_image()
}

pub(super) fn replay(load: impl Fn(&str) -> Result<RgbaImage>) -> Result<()> {
    let before = load("resize-19")?;
    let at = load("resize-20")?;
    let after = load("resize-21")?;
    ensure!(
        before != at && at != after && before != after,
        "missing resize reply"
    );

    for delay in [50, 100, 200, 300] {
        let old = terminal_rows(&load(&format!("Live-{delay}"))?);
        let pending = terminal_rows(&load(&format!("Replay-{delay}-partial"))?);
        let applied = terminal_rows(&load(&format!("Replay-{delay}"))?);
        ensure!(old == pending, "partial replay leaked at {delay} ms");
        ensure!(old != applied, "missing replay at {delay} ms");
    }
    Ok(())
}

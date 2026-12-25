//! Alternate each operation with its reverse. Capture a reference cycle
//! before measuring so a later correct image cannot excuse a stale one.

mod divider;
mod load;

use super::session::{self, Session};
use anyhow::{Context as _, Result, ensure};
use gpui::{
    App, AsyncApp, KeyUpEvent, Keystroke, PlatformInput, ScrollDelta, ScrollEvent, Window, point,
};
use kade_client::PaneId;
use kade_desktop::scene::{Builtin, Driver, HostEvent, State, TerminalEvent};
use kade_protocol::terminal::KeyAction;
use std::thread;
use std::time::Duration;

fn output(driver: &Driver, pane: PaneId, text: String, cx: &mut App) -> Result<()> {
    driver.apply(
        pane,
        HostEvent::Terminal(TerminalEvent::Output(text.into_bytes())),
        cx,
    )
}

fn initialize(driver: &Driver, window: &mut Window, cx: &mut App) -> Result<PaneId> {
    use std::fmt::Write as _;

    let pane = driver.state(window, cx).focus.context("missing terminal")?;
    driver.apply(pane, HostEvent::Ready, cx)?;
    let mut text = String::from("\x1b[?25l");
    for row in 0..96 {
        write!(
            text,
            "\x1b[32mPASS\x1b[0m task-{row:04}   crates/terminal/src/screen.rs\r\n"
        )?;
    }
    text.push_str("$ ");
    output(driver, pane, text, cx)?;
    Ok(pane)
}

fn key(key: &'static str, window: &mut Window, cx: &mut App) -> Result<()> {
    let keystroke = Keystroke::parse(key)?;
    ensure!(
        window.dispatch_keystroke(keystroke.clone(), cx),
        "ignored {key}"
    );
    window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
    Ok(())
}

fn inspect(session: &Session, cx: &mut AsyncApp) -> Result<State> {
    session.perform(cx, |driver, window, cx| Ok(driver.state(window, cx)))
}

pub(super) async fn play(session: &mut Session, samples: u16, cx: &mut AsyncApp) -> Result<()> {
    let first = session.perform(cx, initialize)?;
    session::pause(cx, 250).await;

    typing(session, first, samples, cx).await?;
    load::sustained(session, first, samples, cx).await?;
    scroll(session, samples, cx).await?;
    session.perform(cx, |_, window, cx| key("alt-enter", window, cx))?;
    let second = session.perform(cx, initialize)?;
    ensure!(first != second, "split did not focus a new pane");
    session::pause(cx, 150).await;

    layouts(session, samples, cx).await?;
    divider::drag(session, samples, cx).await?;
    load::resize(session, samples, cx).await?;
    overview(session, samples, cx).await
}

fn swatch(cells: usize) -> String {
    format!(
        "\x1b[H\x1b[2K\x1b[48;2;17;198;93m{}\x1b[0m",
        " ".repeat(cells)
    )
}

fn echo(session: &Session, pane: PaneId, cx: &mut AsyncApp) -> Result<()> {
    session.perform(cx, |driver, window, cx| {
        drop(driver.drain(pane, cx)?);
        key("x", window, cx)
    })?;
    session.perform(cx, |driver, _, cx| {
        let input = driver.drain(pane, cx)?;
        let [down, up] = input.as_slice() else {
            anyhow::bail!("expected a key press and release");
        };
        for (input, action) in [(down, KeyAction::Press), (up, KeyAction::Release)] {
            let event = input.key_event().context("missing keyboard input")?;
            ensure!(event.key == "x" && event.action == action, "unexpected key");
        }
        output(driver, pane, swatch(12), cx)
    })
}

async fn typing(
    session: &mut Session,
    pane: PaneId,
    samples: u16,
    cx: &mut AsyncApp,
) -> Result<()> {
    for sample in 0..=samples {
        session::pause(cx, 1100).await;
        session
            .observe(cx, "idle-key", "long-bar", sample == 0, |session, cx| {
                echo(session, pane, cx)
            })
            .await?;
        session
            .observe(cx, "output", "short-bar", sample == 0, |session, cx| {
                session.perform(cx, |driver, _, cx| output(driver, pane, swatch(4), cx))
            })
            .await?;
        session
            .observe(cx, "typing", "long-bar", sample == 0, |session, cx| {
                echo(session, pane, cx)
            })
            .await?;
        session
            .observe(cx, "slow-frame", "short-bar", sample == 0, |session, cx| {
                session.perform(cx, |driver, _, cx| {
                    output(driver, pane, swatch(4), cx)?;
                    thread::sleep(Duration::from_millis(24));
                    Ok(())
                })
            })
            .await?;
    }

    Ok(())
}

async fn scroll(session: &mut Session, samples: u16, cx: &mut AsyncApp) -> Result<()> {
    for sample in 0..=samples {
        for (lines, label) in [(4., "history"), (-4., "bottom")] {
            session
                .observe(cx, "scroll", label, sample == 0, |session, cx| {
                    session.perform(cx, |driver, window, cx| {
                        let state = driver.state(window, cx);
                        let pane = &state.panes[0];
                        let position = pane.terminal.context("missing scroll target")?.center();
                        let before = driver.scroll_position(pane.id, cx)?;
                        window.dispatch_event(
                            PlatformInput::Scroll(ScrollEvent {
                                position,
                                delta: ScrollDelta::Lines(point(0., lines)),
                                ..ScrollEvent::default()
                            }),
                            cx,
                        );
                        ensure!(
                            driver.scroll_position(pane.id, cx)? != before,
                            "wheel had no effect"
                        );
                        Ok(())
                    })
                })
                .await?;
        }
    }

    Ok(())
}

async fn layouts(session: &mut Session, samples: u16, cx: &mut AsyncApp) -> Result<()> {
    for sample in 0..=samples {
        for (action, shortcut) in [
            ("zoom", "alt-f"),
            ("restore", "alt-f"),
            ("float", "cmd-alt-enter"),
            ("dock", "cmd-alt-enter"),
        ] {
            session
                .observe(cx, action, action, sample == 0, |session, cx| {
                    session.perform(cx, |_, window, cx| key(shortcut, window, cx))
                })
                .await?;
            let state = inspect(session, cx)?;
            ensure!(state.zoomed == (action == "zoom"), "unexpected zoom state");
            ensure!(
                state.panes.iter().any(|p| p.floating) == (action == "float"),
                "unexpected layer"
            );
        }
    }

    Ok(())
}

async fn overview(session: &mut Session, samples: u16, cx: &mut AsyncApp) -> Result<()> {
    for _ in 1..16 {
        session.perform(cx, |driver, window, cx| {
            driver.command(Builtin::NewTab, window, cx);
            initialize(driver, window, cx)
        })?;
        session::pause(cx, 30).await;
    }
    ensure!(inspect(session, cx)?.tabs == 16, "incomplete overview");

    for sample in 0..=samples {
        for (action, shortcut) in [("overview", "alt-g"), ("return", "escape")] {
            session
                .observe(cx, action, action, sample == 0, |session, cx| {
                    session.perform(cx, |_, window, cx| key(shortcut, window, cx))
                })
                .await?;
            ensure!(
                inspect(session, cx)?.overview == (action == "overview"),
                "overview did not toggle"
            );
        }
    }

    Ok(())
}

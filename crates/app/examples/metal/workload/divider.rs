//! A divider drag, a coalesced reversal and release at a known position.

use super::{Session, session};
use anyhow::{Result, ensure};
use gpui::{
    AsyncApp, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point, px,
};

pub(super) async fn drag(session: &mut Session, samples: u16, cx: &mut AsyncApp) -> Result<()> {
    use anyhow::Context as _;

    let state = super::inspect(session, cx)?;
    let [left, right] = &state.panes[..] else {
        anyhow::bail!("expected two docked terminals");
    };
    let divider = left.tile.right;
    ensure!(divider == right.tile.left, "panes must share a divider");
    let x = i16::try_from(state.sidebar_width + divider)?;
    let position = point(
        px(f32::from(x)),
        left.terminal.context("missing bounds")?.center().y,
    );
    session.perform(cx, |_, window, cx| {
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                ..MouseMoveEvent::default()
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                click_count: 1,
                button: MouseButton::Left,
                ..MouseDownEvent::default()
            }),
            cx,
        );
        Ok(())
    })?;
    session::pause(cx, 120).await;

    for sample in 0..=samples {
        let steps: [(&str, &[i16]); 2] = [("resize", &[48]), ("reverse", &[68, -32, 0])];
        for (label, offsets) in steps {
            session
                .observe(cx, label, label, sample == 0, |session, cx| {
                    session.perform(cx, |_, window, cx| {
                        for offset in offsets {
                            let position = position + point(px(f32::from(*offset)), px(0.));
                            window.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position,
                                    pressed_button: Some(MouseButton::Left),
                                    ..MouseMoveEvent::default()
                                }),
                                cx,
                            );
                        }
                        Ok(())
                    })
                })
                .await?;
            let final_offset = offsets.last().context("empty drag")?;
            let observed = super::inspect(session, cx)?.panes[0].tile.right;
            ensure!(
                (observed - divider - i32::from(*final_offset)).abs() <= 1,
                "divider missed {label} at {observed}"
            );
        }
    }

    session.perform(cx, |_, window, cx| {
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                click_count: 1,
                button: MouseButton::Left,
                ..MouseUpEvent::default()
            }),
            cx,
        );
        Ok(())
    })?;
    session::pause(cx, 100).await;
    ensure!(
        super::inspect(session, cx)?.panes[0].tile.right == divider,
        "release moved divider"
    );
    Ok(())
}

//! Keep unrelated output outside the checked area during keyboard input.
//! An earlier presentation of that output cannot satisfy the key's check.

use super::{Session, session};
use anyhow::{Result, ensure};
use gpui::{AsyncApp, px, size};
use kade_client::PaneId;

pub(super) async fn sustained(
    session: &mut Session,
    pane: PaneId,
    samples: u16,
    cx: &mut AsyncApp,
) -> Result<()> {
    for sample in 0..=samples {
        let driver = session.perform(cx, |driver, _, _| Ok(driver.clone()))?;
        let stream = cx.spawn(async move |cx| {
            for row in 0..64 {
                let text = format!("\x1b[10;1H\x1b[2Kbuilding object {row:04}");
                cx.update(|cx| super::output(&driver, pane, text, cx))?;
                session::pause(cx, 4).await;
            }
            anyhow::Ok(())
        });
        session::pause(cx, 26).await;

        session
            .observe(cx, "loaded-key", "long-bar", sample == 0, |session, cx| {
                super::echo(session, pane, cx)
            })
            .await?;
        session
            .observe(
                cx,
                "live-output",
                "short-bar",
                sample == 0,
                |session, cx| {
                    session.perform(cx, |driver, _, cx| {
                        super::output(driver, pane, super::swatch(4), cx)
                    })
                },
            )
            .await?;
        stream.await?;
    }
    Ok(())
}

pub(super) async fn resize(session: &mut Session, samples: u16, cx: &mut AsyncApp) -> Result<()> {
    let original = session.perform(cx, |_, window, _| Ok(window.viewport_size()))?;
    let start = super::inspect(session, cx)?.panes[0].tile.right;
    let narrow = size(
        original.width - px(f32::from(session::NARROW_BY)),
        original.height,
    );
    for sample in 0..=samples {
        for (target, label) in [(narrow, "narrow"), (original, "full-size")] {
            session
                .observe(cx, "window-resize", label, sample == 0, |session, cx| {
                    session.perform(cx, |_, window, _| {
                        window.resize(target);
                        Ok(())
                    })
                })
                .await?;

            let actual = session.perform(cx, |_, window, _| Ok(window.viewport_size()))?;
            ensure!(
                target == actual,
                "AppKit did not apply the requested window size"
            );
            let boundary = super::inspect(session, cx)?.panes[0].tile.right;
            let expected = if target == original {
                start
            } else {
                start - i32::from(session::NARROW_BY) / 2
            };
            ensure!(
                (boundary - expected).abs() <= 1,
                "split did not follow the window"
            );
        }
    }
    Ok(())
}

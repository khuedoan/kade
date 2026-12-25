//! Open one native layer. The trace joins drawable IDs only within this layer.

use super::workload;
use anyhow::{Context as _, Result, ensure};
use gpui::{
    App, AppContext as _, AsyncApp, Bounds, Pixels, TitlebarOptions, Window, WindowBounds,
    WindowHandle, WindowOptions, px, size,
};
use kade_desktop::scene::{self, Driver, Workspace, metal};
use objc2_app_kit::NSEvent;
use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;
use std::{env, fs};

pub(super) fn run() -> Result<()> {
    let destination = PathBuf::from(env::var_os("KADE_STEPS").context("missing KADE_STEPS")?);
    let repetitions = env::var("KADE_SAMPLES")?.parse::<u16>()?;
    ensure!(repetitions > 0, "request at least one sample");
    gpui_platform::application()
        .with_assets(kade_desktop::Icons)
        .run(move |cx| {
            cx.set_app_identity("dev.kade.measure", "Kade");
            let setup = metal::record(cx);
            scene::prepare(cx);
            cx.spawn(async move |cx| {
                let report = match setup {
                    Ok(()) => measure(cx, repetitions).await,
                    Err(error) => Err(error),
                };
                // AppKit terminates the process from quit. Flush the result first.
                let observed = report.and_then(|report| {
                    fs::write(destination, serde_json::to_vec_pretty(&report)?)?;
                    Ok(())
                });
                if let Err(error) = observed {
                    eprintln!("Native measurement failed: {error:#}");
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
            cx.activate(true);
        });

    Ok(())
}

#[derive(Serialize)]
struct Report {
    scale: f32,
    samples: u16,
    steps: Vec<Step>,
}

#[derive(Serialize)]
struct Step {
    id: usize,
    action: &'static str,
    expected: &'static str,
    start: u64,
    end: u64,
    settled: u64,
    reference: bool,
}

pub(super) struct Session {
    window: WindowHandle<Workspace>,
    driver: Driver,
    steps: Vec<Step>,
}

pub(super) const NARROW_BY: i16 = 64;

fn measurement_bounds(cx: &App) -> Bounds<Pixels> {
    let mut bounds = Bounds::centered(None, size(px(920.), px(580.)), cx);

    // Crossing a stationary pointer causes AppKit to dispatch a mouse exit
    // during resize. Place the test window without moving the user's pointer.
    let pointer = Pixels::from(NSEvent::mouseLocation().x);
    let swept = px(f32::from(NARROW_BY) + 1.);
    if bounds.right() - swept < pointer
        && pointer <= bounds.right()
        && let Some(display) = cx.primary_display()
        && bounds.left() - swept >= display.visible_bounds().left()
    {
        bounds.origin.x -= swept;
    }

    bounds
}

async fn measure(cx: &mut AsyncApp, repetitions: u16) -> Result<Report> {
    let window = cx
        .update(|cx| {
            let bounds = measurement_bounds(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    appears_transparent: true,
                    ..TitlebarOptions::default()
                }),
                app_owns_titlebar_drag: true,
                ..WindowOptions::default()
            };
            cx.open_window(options, |window, cx| {
                metal::configure(window);
                cx.new(|cx| scene::new(window, cx))
            })
        })
        .await?;

    let (driver, scale) = window.update(cx, |workspace, window, cx| {
        window.activate_window();
        (workspace.driver(cx), window.scale_factor())
    })?;
    let mut session = Session {
        window,
        driver,
        steps: Vec::new(),
    };
    pause(cx, 250).await;
    session.perform(cx, |_, window, _| {
        ensure!(
            window.is_visible(),
            "the measurement window is covered or the display is asleep"
        );
        Ok(())
    })?;
    workload::play(&mut session, repetitions, cx).await?;
    pause(cx, 200).await;

    Ok(Report {
        scale,
        samples: repetitions,
        steps: session.steps,
    })
}

pub(super) async fn pause(cx: &AsyncApp, millis: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(millis))
        .await;
}

impl Session {
    pub(super) fn perform<R>(
        &self,
        cx: &mut AsyncApp,
        action: impl FnOnce(&Driver, &mut Window, &mut App) -> Result<R>,
    ) -> Result<R> {
        // Dispatch may synchronously draw. Keep the root entity available to GPUI.
        cx.update_window(self.window.into(), |_, window, cx| {
            action(&self.driver, window, cx)
        })?
    }

    pub(super) async fn observe(
        &mut self,
        cx: &mut AsyncApp,
        name: &'static str,
        expected: &'static str,
        reference: bool,
        action: impl FnOnce(&Self, &mut AsyncApp) -> Result<()>,
    ) -> Result<()> {
        let start = metal::now()?;
        action(self, cx).with_context(|| format!("action {name}"))?;
        let end = metal::now()?;
        pause(cx, if reference { 200 } else { 110 }).await;

        self.steps.push(Step {
            id: self.steps.len() + 1,
            action: name,
            expected,
            start,
            end,
            settled: metal::now()?,
            reference,
        });
        Ok(())
    }
}

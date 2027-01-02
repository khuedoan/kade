//! Check the tab selector and activity marks together on a compact desktop.

use anyhow::{Context as _, Result, ensure};
use gpui::prelude::*;
use gpui::{
    AnyWindowHandle, DevicePixels, PlatformAtlas, PlatformHeadlessRenderer, PlatformTextSystem,
    Scene, Size, TestAppContext, px, size,
};
use image::RgbaImage;
use kade_app::scene::{self, Builtin, HostEvent, TerminalEvent};
use kade_protocol::terminal::ProgramStatus;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

const SETTINGS: &str = r"
    return {
        workspace = {
            activity_animations = { blocked = true },
            program_notifications = false,
        },
    }
";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Indicators {
    chevrons: usize,
    dots: usize,
}

struct Observer {
    renderer: Box<dyn PlatformHeadlessRenderer>,
    observed: Rc<Cell<Indicators>>,
}

impl PlatformHeadlessRenderer for Observer {
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> Result<gpui::BgraImage> {
        let mut frame = Indicators::default();
        for sprite in &scene.monochrome_sprites {
            if sprite.animation == gpui::SpriteAnimationId::NONE {
                continue;
            }

            let [[a, b], [c, d]] = sprite.transformation.rotation_scale;
            if c.abs() > 0.5 {
                ensure!(
                    a.abs() < 1e-5
                        && (b + 1.).abs() < 1e-5
                        && (c - 1.).abs() < 1e-5
                        && d.abs() < 1e-5,
                    "the tab chevron must point down"
                );
                frame.chevrons += 1;
            } else {
                ensure!(
                    (a - d).abs() < 1e-5 && b.abs() < 1e-5 && c.abs() < 1e-5,
                    "activity marks must remain round"
                );
                frame.dots += 1;
            }
        }
        self.observed.set(frame);
        self.renderer.render_scene_to_image(scene, size)
    }

    fn render_scene(&mut self, scene: &Scene, size: Size<DevicePixels>) -> Result<()> {
        self.renderer.render_scene(scene, size)
    }

    fn sprite_atlas(&self) -> Rc<dyn PlatformAtlas> {
        self.renderer.sprite_atlas()
    }
}

fn capture(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Result<RgbaImage> {
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.draw(cx))?;
    crate::screenshot(cx, handle)
}

fn context(
    text_system: Arc<dyn PlatformTextSystem>,
    observed: Rc<Cell<Indicators>>,
) -> Result<TestAppContext> {
    let cx = TestAppContext::builder()
        .with_text_system(text_system)
        .with_assets(Arc::new(kade_app::Icons))
        .with_renderer_factory(move || {
            let renderer =
                gpui_platform::current_headless_renderer()?.context("no headless renderer")?;
            Ok(Some(Box::new(Observer {
                renderer,
                observed: Rc::clone(&observed),
            })))
        })
        .build();
    cx.update(scene::prepare);
    cx.update(|cx| scene::configure(SETTINGS, cx))?;

    Ok(cx)
}

fn blocked() -> Result<HostEvent> {
    let status = serde_json::from_str(r#"{"state":"blocked"}"#)?;
    Ok(HostEvent::Terminal(TerminalEvent::Program(status)))
}

fn cleared() -> HostEvent {
    HostEvent::Terminal(TerminalEvent::Program(ProgramStatus::default()))
}

pub(super) fn check(text_system: Arc<dyn PlatformTextSystem>) -> Result<()> {
    let observed = Rc::new(Cell::new(Indicators::default()));
    let mut cx = context(text_system, Rc::clone(&observed))?;
    let window = cx.open_headless_window(size(px(660.), px(520.)), |window, cx| {
        cx.new(|cx| scene::new(window, cx))
    })?;
    let driver = cx.update(|cx| window.read(cx).map(|root| root.driver(cx)))?;

    let first = cx
        .update_window(window.into(), |_, w, cx| driver.state(w, cx).focus)?
        .context("missing first pane")?;
    cx.update(|cx| driver.apply(first, HostEvent::Ready, cx))?;

    cx.update_window(window.into(), |_, w, cx| {
        driver.command(Builtin::NewTab, w, cx);
    })?;
    let state = cx.update_window(window.into(), |_, w, cx| driver.state(w, cx))?;
    let second = state.focus.context("missing second pane")?;
    ensure!(state.tabs == 2 && first != second, "expected two tabs");
    cx.update(|cx| driver.apply(second, HostEvent::Ready, cx))?;

    let idle = capture(&mut cx, window.into())?;
    ensure!(observed.get() == Indicators::default(), "idle marks moved");

    cx.update(|cx| driver.apply(first, blocked()?, cx))?;
    let other = capture(&mut cx, window.into())?;
    ensure!(
        observed.get().chevrons == 1,
        "the other tab needs attention"
    );
    ensure!(other != idle, "attention did not reach the visible window");

    cx.update(|cx| driver.apply(second, blocked()?, cx))?;
    let active = capture(&mut cx, window.into())?;
    let pulse = observed.get();
    ensure!(
        pulse.chevrons == 1 && pulse.dots > 0,
        "both tabs should show activity {pulse:?}"
    );
    ensure!(
        active != other,
        "no activity mark appeared for the current tab"
    );

    cx.update(|cx| cx.set_reduce_motion(true));
    let reduced = capture(&mut cx, window.into())?;
    ensure!(
        observed.get() == Indicators::default(),
        "reduced motion still requested animation"
    );
    ensure!(
        reduced == active,
        "reduced motion should keep the first pose"
    );

    cx.update(|cx| cx.set_reduce_motion(false));
    capture(&mut cx, window.into())?;
    ensure!(observed.get() == pulse, "motion did not resume");

    cx.update(|cx| driver.apply(first, cleared(), cx))?;
    capture(&mut cx, window.into())?;
    let current = observed.get();
    ensure!(
        current.chevrons == 0 && current.dots > 0,
        "a local prompt must leave the selector still {current:?}"
    );

    cx.update(|cx| driver.apply(second, cleared(), cx))?;
    let restored = capture(&mut cx, window.into())?;
    ensure!(
        observed.get() == Indicators::default(),
        "an animation remained after clearing"
    );
    ensure!(restored == idle, "a marker remained after clearing");

    Ok(())
}

//! Drive a native offscreen Kade window with the deterministic GPUI dispatcher.

use anyhow::{Context as _, Result, ensure};
use gpui::prelude::*;
use gpui::{
    App, KeyUpEvent, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    PlatformAtlas, PlatformInput, PlatformTextSystem, Point, TestAppContext, Window, WindowHandle,
    px, size,
};
use image::RgbaImage;
use kade_app::scene::{self, Builtin, Driver, HostEvent, Input, State, TerminalEvent, Workspace};
use kade_client::PaneId;
use std::cell::OnceCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub(super) const REFRESH: Duration = Duration::from_nanos(4_166_667);

pub(super) struct Desktop {
    pub(super) cx: TestAppContext,
    pub(super) driver: Driver,
    pub(super) scale: f32,
    atlas: Rc<dyn PlatformAtlas>,
    window: WindowHandle<Workspace>,
}

#[derive(Clone, Copy)]
pub(super) enum Pointer {
    Hover,
    Grab,
    Drag,
    Release,
}

impl Desktop {
    pub(super) fn open(text: Arc<dyn PlatformTextSystem>, theme: &str, scale: f32) -> Result<Self> {
        let atlas = Rc::new(OnceCell::new());
        let target = Rc::clone(&atlas);
        let mut cx = TestAppContext::builder()
            .with_text_system(text)
            .with_assets(Arc::new(kade_app::Icons))
            .with_renderer_factory(move || {
                let renderer =
                    gpui_platform::current_headless_renderer()?.context("no platform renderer")?;
                target.get_or_init(|| renderer.sprite_atlas());
                Ok(Some(renderer))
            })
            .build();

        cx.update(scene::prepare);
        let config = format!(
            "return {{
            theme = {{ mode = '{theme}' }},
            terminal = {{ font_family = 'Fira Mono', font_size = 14, cursor_blink = false }},
            workspace = {{ program_notifications = false }},
        }}"
        );
        cx.update(|cx| scene::configure(&config, cx))?;

        let window = cx.open_headless_window(size(px(1136.), px(536.)), |window, cx| {
            cx.new(|cx| scene::new(window, cx))
        })?;
        gpui::VisualTestContext::from_window(window.into(), &cx)
            .simulate_scale_factor_change(scale);
        cx.update_window(window.into(), |_, w, _| w.activate_window())?;
        cx.run_until_parked();

        let driver = cx.update(|cx| window.read(cx).map(|root| root.driver(cx)))?;
        let atlas = Rc::clone(atlas.get().context("window has no sprite atlas")?);
        let mut desk = Self {
            cx,
            driver,
            scale,
            atlas,
            window,
        };
        let first = desk.focus()?;
        desk.reply(first, HostEvent::Ready)?;
        Ok(desk)
    }

    pub(super) fn state(&mut self) -> Result<State> {
        self.cx
            .update_window(self.window.into(), |_, w, cx| self.driver.state(w, cx))
    }

    pub(super) fn focus(&mut self) -> Result<PaneId> {
        self.state()?.focus.context("no focused terminal")
    }

    pub(super) fn reply(&self, pane: PaneId, event: HostEvent) -> Result<()> {
        self.cx.update(|cx| self.driver.apply(pane, event, cx))
    }

    pub(super) fn output(&self, pane: PaneId, text: &str) -> Result<()> {
        self.reply(
            pane,
            HostEvent::Terminal(TerminalEvent::Output(text.as_bytes().to_vec())),
        )
    }

    pub(super) fn drain(&self, pane: PaneId) -> Result<Vec<Input>> {
        self.cx.update(|cx| self.driver.drain(pane, cx))
    }

    fn dispatch(&mut self, send: impl FnOnce(&Driver, &mut Window, &mut App)) -> Result<()> {
        self.cx
            .update_window(self.window.into(), |_, w, cx| send(&self.driver, w, cx))
    }

    pub(super) fn command(&mut self, action: Builtin) -> Result<()> {
        self.dispatch(|driver, w, cx| driver.command(action, w, cx))
    }

    pub(super) fn key(&mut self, key: &'static str) -> Result<()> {
        let keystroke = Keystroke::parse(key)?;
        let mut handled = false;
        self.dispatch(|_, window, cx| {
            handled = window.dispatch_keystroke(keystroke.clone(), cx);
            window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        })?;
        ensure!(handled, "unhandled key {key}");
        Ok(())
    }

    pub(super) fn pointer(&mut self, action: Pointer, position: Point<Pixels>) -> Result<()> {
        let event = match action {
            Pointer::Hover | Pointer::Drag => PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: matches!(action, Pointer::Drag).then_some(MouseButton::Left),
                ..MouseMoveEvent::default()
            }),
            Pointer::Grab => PlatformInput::MouseDown(MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..MouseDownEvent::default()
            }),
            Pointer::Release => PlatformInput::MouseUp(MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..MouseUpEvent::default()
            }),
        };
        self.dispatch(|_, w, cx| {
            w.dispatch_event(event, cx);
        })
    }

    pub(super) fn draw(&mut self) -> Result<RgbaImage> {
        self.dispatch(|_, w, cx| w.draw(cx))?;
        crate::screenshot(&mut self.cx, self.window.into())
    }

    pub(super) fn tick(&mut self, delay: Duration) -> Result<RgbaImage> {
        self.cx.advance_clock(delay);
        self.cx.run_until_parked();
        self.draw()
    }

    pub(super) fn fresh(&mut self) -> Result<RgbaImage> {
        self.window.update(&mut self.cx, |root, window, cx| {
            root.discard_surface_cache(cx);
            window.refresh();
        })?;
        let image = self.draw()?;

        let paints = self.cx.update(|cx| {
            self.window
                .read(cx)
                .map(|root| root.take_surface_paints(cx))
        })?;
        ensure!(
            !paints.panes.is_empty(),
            "reference draw skipped all terminals"
        );
        Ok(image)
    }
}

pub(super) fn fill_atlas(desk: &Desktop) -> Result<()> {
    use gpui::{AtlasKey, DevicePixels, GlyphId, RenderGlyphParams, font};
    use std::borrow::Cow;

    let font_id = desk.cx.text_system().resolve_font(&font("Fira Mono"));
    let size = size(DevicePixels(192), DevicePixels(192));
    let mask = vec![0x7f; 192 * 192];
    let mut first = None;

    for index in 0..256 {
        let key = AtlasKey::Glyph(RenderGlyphParams {
            font_id,
            glyph_id: GlyphId(0x10_0000 + index),
            font_size: px(192.),
            scale_factor: desk.scale,
            is_emoji: false,
            subpixel_rendering: false,
            subpixel_variant: gpui::point(0, 0),
            dilation: 0,
        });
        let tile = desk
            .atlas
            .get_or_insert_with(key, &mut || Ok(Some((size, Cow::Borrowed(&mask)))))?
            .context("atlas did not allocate a tile")?;

        let original = *first.get_or_insert(tile.texture_id);
        if original != tile.texture_id {
            println!(
                "{} glyph tiles crossed texture {} to {}",
                index + 1,
                original.index,
                tile.texture_id.index
            );
            return Ok(());
        }
    }

    anyhow::bail!("the glyph atlas did not roll over")
}

pub(super) fn recover_atlas(desk: &mut Desktop) -> Result<()> {
    desk.atlas
        .remove_where(&mut |key| matches!(key, gpui::AtlasKey::Glyph(_)));

    // GPUI handles a platform force_render request after device loss with
    // Window::refresh before drawing. The headless driver calls draw directly.
    // Keep all Kade caches intact so the first frame tests real recovery.
    desk.dispatch(|_, window, _| window.refresh())
}

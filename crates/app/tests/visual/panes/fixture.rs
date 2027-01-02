//! Count completed surface paints and compare the normal draw with a full redraw.

use anyhow::{Context as _, Result, ensure};
use gpui::prelude::*;
use gpui::{
    App, KeyUpEvent, Keystroke, PlatformInput, TestAppContext, Window, WindowHandle, px, size,
};
use image::RgbaImage;
use kade_app::scene::{
    self, Builtin, Driver, HostEvent, State, SurfacePaints, TerminalEvent, Workspace,
};
use kade_client::PaneId;
use kade_protocol::api::window::SplitDirection;
use kade_protocol::terminal::KeyAction;
use std::env;
use std::path::PathBuf;

pub(super) struct Split<'app> {
    pub(super) cx: &'app mut TestAppContext,
    window: WindowHandle<Workspace>,
    pub(super) driver: Driver,
    pub(super) left: PaneId,
    pub(super) right: PaneId,
}

impl<'app> Split<'app> {
    pub(super) fn try_new(cx: &'app mut TestAppContext) -> Result<Self> {
        use std::fmt::Write as _;

        cx.update(|cx| scene::configure("return { theme = { mode = 'dark' } }", cx))?;
        let window = cx.open_headless_window(size(px(1250.), px(708.)), |window, cx| {
            cx.new(|cx| scene::new(window, cx))
        })?;
        cx.run_until_parked();

        let driver = cx.update(|cx| window.read(cx).map(|workspace| workspace.driver(cx)))?;
        let (left, right) = cx.update_window(window.into(), |_, win, cx| {
            win.activate_window();
            let left = driver.state(win, cx).focus.context("first pane")?;
            driver.apply(left, HostEvent::Ready, cx)?;
            driver.command(Builtin::Split(SplitDirection::Right), win, cx);
            let right = driver.state(win, cx).focus.context("second pane")?;
            ensure!(left != right, "split did not create a terminal");
            driver.apply(right, HostEvent::Ready, cx)?;
            driver.publish_tabs(cx)?;
            Ok::<_, anyhow::Error>((left, right))
        })??;

        let mut view = Self {
            cx,
            window,
            driver,
            left,
            right,
        };

        let mut history = String::new();
        for n in 0..96 {
            let sample = match n % 4 {
                0 | 1 => "\x1b[36msrc/lib.rs\x1b[0m 8.7 ms",
                2 => "cafe\u{301}  🦀  東京",
                _ => "\x1b[3mitalic\x1b[0m  \x1b[4munderline\x1b[0m",
            };
            write!(history, "\x1b[32mok\x1b[0m {n:03}   {sample}\r\n")?;
        }

        for pane in [left, right] {
            view.output(pane, history.as_bytes())?;
            view.output(pane, b"$ ")?;
        }
        drop(view.draw()?);
        let state = view.state()?;
        ensure!(
            state.panes.len() == 2 && state.sidebar_width > 0,
            "missing split or docked sidebar"
        );
        for pane in state.panes {
            ensure!(
                pane.live && pane.frame_grid == Some(pane.grid),
                "unsettled pane"
            );
            drop(view.cx.update(|cx| view.driver.drain(pane.id, cx))?);
        }

        Ok(view)
    }

    pub(super) fn new_tab(&mut self, label: &str) -> Result<PaneId> {
        let before = self.state()?;
        self.command(Builtin::NewTab)?;
        let after = self.state()?;
        let id = after.focus.context("new tab")?;
        ensure!(
            after.tabs == before.tabs + 1 && after.tab != before.tab && Some(id) != before.focus,
            "could not open new tab {label}"
        );
        self.cx.update(|cx| self.driver.confirm_layout(cx))?;
        self.cx
            .update(|cx| self.driver.apply(id, HostEvent::Ready, cx))?;
        let output = format!("\x1b]2;{label}\x07$ ");
        self.output(id, output.as_bytes())?;
        Ok(id)
    }

    pub(super) fn in_window<T>(
        &mut self,
        read: impl FnOnce(&Driver, &mut Window, &mut App) -> T,
    ) -> Result<T> {
        self.cx
            .update_window(self.window.into(), |_, win, cx| read(&self.driver, win, cx))
    }

    pub(super) fn state(&mut self) -> Result<State> {
        self.in_window(|driver, window, cx| driver.state(window, cx))
    }

    pub(super) fn command(&mut self, action: Builtin) -> Result<()> {
        self.in_window(|driver, window, cx| driver.command(action, window, cx))
    }

    pub(super) fn scale(&self, scale: f32) {
        gpui::VisualTestContext::from_window(self.window.into(), self.cx)
            .simulate_scale_factor_change(scale);
    }

    pub(super) fn mark(&mut self, text: &str) -> Result<()> {
        let pane = self.right;
        self.in_window(|driver, window, cx| driver.mark_text(pane, text, window, cx))
    }

    pub(super) fn key(&mut self, key: &'static str) -> Result<()> {
        let keystroke = Keystroke::parse(key)?;
        self.in_window(|_, window, cx| {
            ensure!(
                window.dispatch_keystroke(keystroke.clone(), cx),
                "ignored {key}"
            );
            window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
            Ok(())
        })?
    }

    pub(super) fn dispatch(&mut self, event: PlatformInput) -> Result<()> {
        self.in_window(|_, window, cx| {
            window.dispatch_event(event, cx);
        })
    }

    pub(super) fn type_and_echo(&mut self, key: &'static str) -> Result<()> {
        let prior = self.cx.update(|cx| self.driver.drain(self.right, cx))?;
        ensure!(
            !prior.iter().any(scene::Input::requests_focus),
            "unexpected user input before {key}"
        );
        self.key(key)?;
        let inputs = self.cx.update(|cx| self.driver.drain(self.right, cx))?;
        let [down, up] = inputs.as_slice() else {
            anyhow::bail!("wrong terminal event count for {key}");
        };
        let text = down.key_event().and_then(|event| event.text.as_deref());
        ensure!(
            text == Some(key)
                && up
                    .key_event()
                    .is_some_and(|event| event.key == key && event.action == KeyAction::Release),
            "wrong key events for {key}"
        );
        self.output(self.right, key.as_bytes())
    }

    pub(super) fn send(&self, pane: PaneId, event: TerminalEvent) -> Result<()> {
        self.cx
            .update(|cx| self.driver.apply(pane, HostEvent::Terminal(event), cx))
    }

    pub(super) fn output(&self, pane: PaneId, bytes: &[u8]) -> Result<()> {
        self.send(pane, TerminalEvent::Output(bytes.to_vec()))
    }

    fn draw(&mut self) -> Result<SurfacePaints> {
        self.cx.run_until_parked();
        self.in_window(|_, win, cx| win.draw(cx))?;
        self.cx.update(|cx| {
            self.window
                .read(cx)
                .map(|root| root.take_surface_paints(cx))
        })
    }

    // During a click or hover the reference draw would replace the control
    // under the pointer between MouseDown and MouseUp. Observe without resetting.
    pub(super) fn observe(&mut self, name: &str) -> Result<Frame> {
        let paints = self.draw()?;
        let image = crate::screenshot(self.cx, self.window.into())?;
        if let Some(folder) = env::var_os("KADE_SURFACE_IMAGES") {
            image.save(PathBuf::from(folder).join(format!("{name}.png")))?;
        }
        println!("panes {name} {paints:?} {:?}", image.dimensions());

        Ok(Frame { image, paints })
    }

    pub(super) fn frame(&mut self, name: &str) -> Result<Frame> {
        let frame = self.observe(name)?;
        self.window.update(self.cx, |root, win, cx| {
            root.discard_surface_cache(cx);
            win.refresh();
        })?;
        let fresh = self.draw()?;
        let reference = crate::screenshot(self.cx, self.window.into())?;
        ensure!(frame.image == reference, "{name} differs from a fresh draw");
        ensure!(!fresh.panes.is_empty(), "{name} rendered no panes");
        if frame.paints.tab_lists > 0 {
            ensure!(fresh.tab_lists > 0, "{name} did not redraw the tab list");
        }
        Ok(frame)
    }
}

pub(super) struct Frame {
    pub(super) image: RgbaImage,
    pub(super) paints: SurfacePaints,
}

impl Frame {
    pub(super) fn only(&self, panes: &[PaneId]) -> Result<()> {
        let expected = panes.iter().map(|&id| (id, 1)).collect();
        ensure!(
            self.paints.panes == expected,
            "expected {expected:?}, got {:?}",
            self.paints
        );
        Ok(())
    }
}

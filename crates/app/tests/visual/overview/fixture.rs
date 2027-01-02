//! Build a real desktop and compare each frame against newly prepared previews.

use anyhow::{Result, ensure};
use gpui::prelude::*;
use gpui::{
    App, KeyUpEvent, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput, ScrollDelta, ScrollEvent, TestAppContext, Window, WindowHandle, point, px, size,
};
use image::RgbaImage;
use kade_app::scene::{self, Builtin, Driver, HostEvent, TerminalEvent, Workspace};
use kade_client::PaneId;
use kade_protocol::WindowId;
use std::collections::BTreeMap;
use std::env;
use std::path::PathBuf;

#[derive(Clone, Copy)]
pub(super) struct Tab {
    pub(super) key: WindowId,
    pub(super) pane: PaneId,
}

pub(super) struct Overview<'app> {
    pub(super) cx: &'app mut TestAppContext,
    window: WindowHandle<Workspace>,
    pub(super) driver: Driver,
    pub(super) tabs: Vec<Tab>,
}

impl<'app> Overview<'app> {
    pub(super) fn try_new(cx: &'app mut TestAppContext) -> Result<Self> {
        cx.update(|cx| scene::configure("return { theme = { mode = 'dark' } }", cx))?;
        let window = cx.open_headless_window(size(px(1320.), px(840.)), |window, cx| {
            cx.new(|cx| scene::new(window, cx))
        })?;
        cx.run_until_parked();

        let driver = cx.update(|cx| window.read(cx).map(|workspace| workspace.driver(cx)))?;
        let mut view = Self {
            cx,
            window,
            driver,
            tabs: Vec::new(),
        };

        view.in_window(|_, win, _| win.activate_window())?;
        for i in 0..16 {
            if i > 0 {
                view.command(Builtin::NewTab)?;
                view.cx.update(|cx| view.driver.confirm_layout(cx))?;
            }
            let tab = view.active()?;
            ensure!(
                view.tabs
                    .iter()
                    .all(|prior| prior.key != tab.key && prior.pane != tab.pane),
                "tab {i} reused an earlier tab or pane"
            );
            view.populate(tab, i)?;
            view.tabs.push(tab);
            drop(view.draw()?);
        }

        view.cx.update(|cx| view.driver.publish_tabs(cx))?;
        view.command(Builtin::TabOverview)?;
        Ok(view)
    }

    pub(super) fn in_window<T>(
        &mut self,
        read: impl FnOnce(&Driver, &mut Window, &mut App) -> T,
    ) -> Result<T> {
        self.cx.update_window(self.window.into(), |_, window, cx| {
            read(&self.driver, window, cx)
        })
    }

    pub(super) fn active(&mut self) -> Result<Tab> {
        use anyhow::Context as _;

        let state = self.in_window(|driver, win, cx| driver.state(win, cx))?;
        Ok(Tab {
            key: state.tab,
            pane: state.focus.context("focused terminal")?,
        })
    }

    pub(super) fn command(&mut self, command: Builtin) -> Result<()> {
        self.in_window(|driver, win, cx| driver.command(command, win, cx))
    }

    pub(super) fn key(&mut self, key: &'static str) -> Result<()> {
        let keystroke = Keystroke::parse(key)?;
        self.in_window(|_, win, cx| {
            ensure!(
                win.dispatch_keystroke(keystroke.clone(), cx),
                "ignored {key}"
            );
            win.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
            Ok(())
        })?
    }

    pub(super) fn populate(&self, tab: Tab, i: usize) -> Result<()> {
        self.cx
            .update(|cx| self.driver.apply(tab.pane, HostEvent::Ready, cx))?;
        let line = format!("Tab {i:02}  \x1b[32mPASS\x1b[0m  waiting for events\r\n");
        let mut rows = line.repeat(12);
        if i.is_multiple_of(4) {
            rows.push_str("\x1b[3;36mItalic\x1b[0m \x1b[4mCafe\u{301}\x1b[0m\r\n");
        } else {
            rows.push_str(&line);
        }
        rows.push_str(&line.repeat(11));

        self.output(tab, rows.as_bytes())
    }

    pub(super) fn output(&self, tab: Tab, bytes: &[u8]) -> Result<()> {
        let event = HostEvent::Terminal(TerminalEvent::Output(bytes.to_vec()));
        self.cx.update(|cx| self.driver.apply(tab.pane, event, cx))
    }

    pub(super) fn resize(&mut self, width: f32, height: f32, scale: f32) -> Result<()> {
        let viewport = size(px(width), px(height));
        self.in_window(|_, win, _| win.resize(viewport))?;
        // TestWindow::resize changes the bounds. Use its platform callback to deliver them.
        gpui::VisualTestContext::from_window(self.window.into(), self.cx)
            .simulate_scale_factor_change(scale);
        self.cx.run_until_parked();
        ensure!(
            self.in_window(|_, win, _| win.viewport_size())? == viewport,
            "resize was ignored"
        );

        Ok(())
    }

    pub(super) fn wheel_down(&mut self) -> Result<()> {
        let input = PlatformInput::Scroll(ScrollEvent {
            position: point(px(160.), px(180.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-60.))),
            ..ScrollEvent::default()
        });
        self.in_window(|_, win, cx| {
            win.dispatch_event(input, cx);
        })
    }

    pub(super) fn drag_first_card(&mut self) -> Result<()> {
        let start = point(px(150.), px(150.));
        let end = point(px(495.), px(150.));
        let events = [
            PlatformInput::MouseMove(MouseMoveEvent {
                position: start,
                ..MouseMoveEvent::default()
            }),
            PlatformInput::MouseDown(MouseDownEvent {
                position: start,
                button: MouseButton::Left,
                click_count: 1,
                ..MouseDownEvent::default()
            }),
            PlatformInput::MouseMove(MouseMoveEvent {
                position: start + point(px(24.), px(0.)),
                pressed_button: Some(MouseButton::Left),
                ..MouseMoveEvent::default()
            }),
            PlatformInput::MouseMove(MouseMoveEvent {
                position: end,
                pressed_button: Some(MouseButton::Left),
                ..MouseMoveEvent::default()
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position: end,
                button: MouseButton::Left,
                click_count: 1,
                ..MouseUpEvent::default()
            }),
        ];

        for event in events {
            self.in_window(|_, win, cx| {
                win.dispatch_event(event, cx);
            })?;
            drop(self.draw()?);
        }

        Ok(())
    }

    pub(super) fn draw(&mut self) -> Result<BTreeMap<WindowId, u64>> {
        self.cx.run_until_parked();
        self.in_window(|_, win, cx| win.draw(cx))?;
        self.cx.update(|cx| {
            self.window
                .read(cx)
                .map(|root| root.take_tab_preview_paints(cx))
        })
    }

    pub(super) fn frame(&mut self, name: &str) -> Result<Frame> {
        let paints = self.draw()?;
        let image = crate::screenshot(self.cx, self.window.into())?;
        if let Some(folder) = env::var_os("KADE_OVERVIEW_IMAGES") {
            image.save(PathBuf::from(folder).join(format!("{name}.png")))?;
        }

        let positions: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(index, tab)| paints.contains_key(&tab.key).then_some(index))
            .collect();
        println!(
            "{name}  {} cards  {} paints  {:?} {positions:?}",
            paints.len(),
            paints.values().sum::<u64>(),
            image.dimensions()
        );
        self.window.update(self.cx, |root, win, cx| {
            root.discard_tab_previews(cx);
            win.refresh();
        })?;
        let fresh = self.draw()?;
        let reference = crate::screenshot(self.cx, self.window.into())?;
        ensure!(
            image == reference,
            "{name} differs from a full repaint with independent line layers"
        );
        ensure!(!fresh.is_empty(), "{name} rendered no previews");

        Ok(Frame {
            image,
            paints,
            visible: fresh,
        })
    }
}

pub(super) struct Frame {
    pub(super) image: RgbaImage,
    paints: BTreeMap<WindowId, u64>,
    visible: BTreeMap<WindowId, u64>,
}

impl Frame {
    pub(super) fn only(&self, tabs: &[Tab]) -> Result<()> {
        let expected = tabs.iter().map(|tab| (tab.key, 1)).collect();
        ensure!(
            self.paints == expected,
            "expected {expected:?}, got {:?}",
            self.paints
        );

        Ok(())
    }

    pub(super) fn visible(&self, tab: Tab) -> bool {
        self.visible.contains_key(&tab.key)
    }

    pub(super) fn color(&self, rgb: [u8; 3]) -> bool {
        self.image.pixels().any(|pixel| pixel.0[..3] == rgb)
    }
}

//! Open a typed desktop window once per sample or once per finite session.

use gpui::{
    App, AppContext as _, BenchAppContext, Bounds, Entity, KeyUpEvent, Keystroke, PlatformInput,
    Window, WindowBounds, WindowHandle, WindowOptions, px, size,
};
use kade_client::PaneId;
use kade_desktop::scene::{self, Builtin, Driver, HostEvent, State, TerminalEvent, Workspace};
use kade_protocol::api::session::Direction;
use kade_protocol::api::window::SplitDirection;
use std::thread;

const WIDTH: f32 = 1320.;
const HEIGHT: f32 = 840.;

pub(super) fn prepare(cx: &mut BenchAppContext) {
    cx.set_asset_source(kade_desktop::Icons);
    cx.update(|cx| {
        scene::prepare(cx);
        scene::configure(
            r#"return { shortcuts = { bindings = {
                ["alt+f"] = "pane.toggle_zoom",
                ["alt+s"] = "sidebar.toggle",
                ["alt+g"] = "window.overview",
            } } }"#,
            cx,
        )
        .expect("common benchmark shortcuts");
    });
}

/// Contents of the 15 idle tabs beside the one receiving live output.
#[derive(Clone, Copy, Debug)]
pub(super) enum History {
    Logs,
    Mixed,
}

/// Keep window cleanup outside both Criterion timing and the trace scope.
pub(super) struct Fixture<'bench, 'measurement> {
    pub(super) window: WindowHandle<Workspace>,
    pub(super) root: Entity<Workspace>,
    pub(super) driver: Driver,
    pub(super) first: PaneId,
    cx: BenchAppContext<'bench, 'measurement>,
}

impl<'bench, 'measurement> Fixture<'bench, 'measurement> {
    pub(super) fn open(cx: &mut BenchAppContext<'bench, 'measurement>) -> Self {
        let viewport = size(px(WIDTH), px(HEIGHT));
        let opening = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, viewport, cx))),
                ..WindowOptions::default()
            };

            cx.open_window(options, |window, cx| cx.new(|cx| scene::new(window, cx)))
        });
        cx.run_until(|| opening.is_ready().then_some(()));
        let window = cx
            .foreground_executor()
            .block_on(opening)
            .expect("open Kade");

        let (root, driver) = window
            .update(cx, |workspace, window, cx| {
                window.activate_window();
                (cx.entity(), workspace.driver(cx))
            })
            .expect("activate Kade");
        cx.run_until_idle();

        let first = window
            .update(cx, |_, window, cx| {
                assert!(
                    window.is_window_active(),
                    "inactive windows throttle animation"
                );
                assert_eq!(
                    window.viewport_size(),
                    viewport,
                    "unexpected benchmark viewport"
                );
                let first = driver.state(window, cx).focus.expect("initial terminal");
                populate(&driver, first, 256, cx);
                first
            })
            .expect("prepare the terminal");
        cx.run_until_idle();

        let fixture = Self {
            window,
            root,
            driver,
            first,
            cx: cx.clone(),
        };
        fixture.inspect(|driver, window, cx| {
            let view = driver.state(window, cx);
            assert_eq!(view.panes.len(), 1, "initial layout must contain one pane");
            let pane = &view.panes[0];
            assert!(
                pane.live && pane.terminal.is_some(),
                "terminal did not mount"
            );
            assert_eq!(pane.frame_grid, Some(pane.grid), "cold layout");
            let screen = driver.screen(first, cx).expect("initial screen");
            assert!(
                screen.grid_text().contains("task-0255"),
                "missing history tail"
            );

            let scene = window.rendered_scene();
            let glyphs = scene.monochrome_sprites.len() + scene.subpixel_sprites.len();
            assert!(
                glyphs > usize::from(pane.grid.rows),
                "missing terminal glyphs"
            );
            assert!(!scene.quads.is_empty(), "missing desktop surfaces");
            drop(driver.drain(first, cx).expect("initial size"));
        });

        fixture
    }

    /// Split each column once and warm all four terminals before timing a change to one.
    pub(super) fn populate_grid(&self) {
        for action in [
            Builtin::Split(SplitDirection::Right),
            Builtin::Split(SplitDirection::Down),
            Builtin::Focus(Direction::Left),
            Builtin::Split(SplitDirection::Down),
        ] {
            self.inspect(|driver, window, cx| {
                driver.command(action, window, cx);
                if matches!(action, Builtin::Split(_)) {
                    let id = driver.state(window, cx).focus.expect("new terminal");
                    populate(driver, id, 256, cx);
                }
            });
            self.cx.run_until_idle();
        }

        self.inspect(|driver, window, cx| {
            let view = driver.state(window, cx);
            assert_eq!(view.panes.len(), 4, "missing grid panes");
            assert!(view.sidebar_width > 0, "missing sidebar");
            for pane in view.panes {
                assert!(pane.live && pane.terminal.is_some(), "missing terminal");
                assert_eq!(pane.frame_grid, Some(pane.grid), "unsettled grid");
                let screen = driver.screen(pane.id, cx).expect("grid terminal frame");
                assert!(screen.grid_text().contains("task-0255"), "missing history");
                drop(driver.drain(pane.id, cx).expect("initial grid size"));
            }
        });
    }

    /// Keep the first terminal available as an inactive output target.
    pub(super) fn populate_overview(&self, history: History) {
        let mut ids = vec![self.first];
        for _ in 1..16 {
            let pane = self.inspect(|driver, window, cx| {
                driver.command(Builtin::NewTab, window, cx);
                let id = driver.state(window, cx).focus.expect("new terminal");
                populate(driver, id, 64, cx);
                id
            });

            assert!(!ids.contains(&pane), "tab reused a terminal");
            ids.push(pane);
            self.cx.run_until_idle();
            // Wait for the PTY resize before positioning text. A cursor
            // jump on the initial 24-row grid drops the rest of the history.
            if matches!(history, History::Mixed) {
                self.inspect(|driver, _, cx| add_prompt(driver, pane, cx));
                self.cx.run_until_idle();
            }

            self.inspect(|driver, window, cx| {
                let rows = usize::from(driver.state(window, cx).panes[0].grid.rows);
                let text = driver.screen(pane, cx).expect("idle tab").grid_text();
                let replaced = match history {
                    History::Logs => 0,
                    History::Mixed => {
                        assert!(text.contains("compile  src/lib.rs"), "missing task");
                        assert!(text.contains("➜  ~/workspace/日本"), "missing prompt");
                        2
                    }
                };
                assert_eq!(
                    text.matches("PASS").count() + replaced + 1,
                    rows,
                    "incomplete terminal history"
                );
            });
        }

        let state = self.state();
        assert_eq!(state.tabs, 16, "incomplete overview fixture");
        assert_ne!(state.focus, Some(self.first), "inactive pane expected");
    }

    pub(super) fn inspect<R>(&self, read: impl FnOnce(&Driver, &mut Window, &mut App) -> R) -> R {
        self.window
            .update(&mut self.cx.clone(), |_, window, cx| {
                read(&self.driver, window, cx)
            })
            .expect("live desktop")
    }

    pub(super) fn state(&self) -> State {
        self.inspect(|driver, window, cx| driver.state(window, cx))
    }
}

impl Drop for Fixture<'_, '_> {
    fn drop(&mut self) {
        if !thread::panicking() {
            self.window
                .update(&mut self.cx, |_, window, _| window.remove_window())
                .expect("release benchmark window");
        }
    }
}

pub(super) fn populate(driver: &Driver, id: PaneId, rows: usize, cx: &mut App) {
    use std::fmt::Write as _;

    driver.apply(id, HostEvent::Ready, cx).expect("open PTY");
    driver.confirm_layout(cx).expect("confirm the pane layout");
    let mut text = String::new();
    for row in 0..rows {
        write!(text, "\x1b[32mPASS\x1b[0m task-{row:04}   \x1b[36mcrates/terminal/src/screen.rs\x1b[0m  8.7 ms\r\n")
            .expect("format history");
    }
    text.push_str("$ ");

    output(driver, id, text.into_bytes(), cx);
}

fn add_prompt(driver: &Driver, id: PaneId, cx: &mut App) {
    let prompt = concat!(
        "\x1b[8;1H\x1b[2K\x1b[3;36mcompile\x1b[0m  \x1b[4msrc/lib.rs\x1b[0m",
        "\x1b[15;1H\x1b[2K\x1b[92m➜\x1b[0m  ~/workspace/日本  cargo test",
    );
    output(driver, id, prompt.as_bytes().to_vec(), cx);
}

pub(super) fn output(driver: &Driver, id: PaneId, bytes: Vec<u8>, cx: &mut App) {
    driver
        .apply(id, HostEvent::Terminal(TerminalEvent::Output(bytes)), cx)
        .expect("host output");
}

pub(super) fn press(key: &'static str, window: &mut Window, cx: &mut App) {
    let keystroke = Keystroke::parse(key).expect("valid benchmark key");
    assert!(
        window.dispatch_keystroke(keystroke.clone(), cx),
        "ignored {key}"
    );
    window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
}

//! Live divider motion, reversal and release. Validate both viewer and PTY sizes.

use gpui::{
    App, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point,
    Window, point, px,
};
use kade_desktop::scene::{Driver, Input, State};

#[derive(Clone, Copy)]
pub(super) enum Step {
    Hover,
    Grab,
    Move(i16),
    Release,
}

pub(super) struct Drag {
    origin: Point<Pixels>,
    start: i32,
    delta: i16,
}

fn logical(units: i32) -> Pixels {
    px(f32::from(
        i16::try_from(units).expect("benchmark window coordinate"),
    ))
}

impl Drag {
    pub(super) fn new(state: &State) -> Self {
        let [left, right] = &state.panes[..] else {
            panic!("expected two side-by-side panes");
        };
        let start = left.tile.right;
        assert_eq!(start, right.tile.left, "expected a single vertical divider");

        let x = logical(state.sidebar_width + start);
        let y = left.terminal.expect("terminal bounds").center().y;
        Self {
            origin: point(x, y),
            start,
            delta: 0,
        }
    }

    pub(super) fn send(&mut self, step: Step, driver: &Driver, window: &mut Window, cx: &mut App) {
        if let Step::Move(delta) = step {
            self.delta = delta;
        }

        let position = self.origin + point(px(f32::from(self.delta)), px(0.));
        let event = match step {
            Step::Hover | Step::Move(_) => PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: matches!(step, Step::Move(_)).then_some(MouseButton::Left),
                ..MouseMoveEvent::default()
            }),
            Step::Grab => PlatformInput::MouseDown(MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..MouseDownEvent::default()
            }),
            Step::Release => PlatformInput::MouseUp(MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..MouseUpEvent::default()
            }),
        };
        window.dispatch_event(event, cx);

        let state = driver.state(window, cx);
        let [left, right] = &state.panes[..] else {
            panic!("lost a pane during resize");
        };
        assert_eq!(
            left.tile.right, right.tile.left,
            "tiles overlap or leave a gap"
        );
        assert_eq!(
            left.tile.right,
            self.start + i32::from(self.delta),
            "divider lag or release jump"
        );

        for pane in &state.panes {
            let received = driver.drain(pane.id, cx).expect("terminal input");
            if matches!(step, Step::Move(_)) {
                let mut sizes = received.into_iter().filter_map(|input| match input {
                    Input::Fit(size) => Some(size.into()),
                    _ => None,
                });
                assert_eq!(sizes.next(), Some(pane.grid), "PTY did not resize live");
                assert_eq!(sizes.next(), None, "redundant resize");
            }
        }
    }
}

//! Deliver real input to the last rendered hit boxes.

use super::{REFRESH, Workspace};
use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point};

impl Workspace {
    pub(super) fn grab(&mut self, position: Point<Pixels>) {
        self.cx
            .simulate_mouse_move(position, None, Modifiers::none());
        self.refresh(REFRESH);
        self.cx
            .simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
        self.refresh(REFRESH);
    }

    pub(super) fn drag_to(&mut self, position: Point<Pixels>, modifiers: Modifiers) {
        self.cx
            .simulate_mouse_move(position, MouseButton::Left, modifiers);
        self.refresh(REFRESH);
    }

    pub(super) fn release(&mut self, position: Point<Pixels>, modifiers: Modifiers) {
        self.cx
            .simulate_mouse_up(position, MouseButton::Left, modifiers);
        self.refresh(REFRESH);
    }

    pub(super) fn double_click(&mut self, start: Point<Pixels>, end: Point<Pixels>) {
        self.cx.simulate_click(start, Modifiers::none());
        self.refresh(REFRESH);
        self.cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: start,
            click_count: 2,
            ..MouseDownEvent::default()
        });

        if start != end {
            self.drag_to(end, Modifiers::none());
        }
        self.cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position: end,
            click_count: 2,
            modifiers: Modifiers::none(),
        });
        self.refresh(REFRESH);
    }
}

use gpui::{App, Global, InputHandler, VisualTestContext};
use std::cell::Cell;

#[derive(Default)]
struct Capture(Cell<Option<Box<dyn InputHandler>>>);

impl Global for Capture {}

pub(super) fn record<T: InputHandler>(make: impl FnOnce() -> T, cx: &App) {
    if let Some(capture) = cx.try_global::<Capture>() {
        capture.0.set(Some(Box::new(make())));
    }
}

pub(crate) fn input(cx: &mut VisualTestContext) -> Box<dyn InputHandler> {
    cx.update(|window, cx| {
        cx.set_global(Capture::default());
        window.refresh();
        window.draw(cx).clear(cx);
        cx.remove_global::<Capture>()
            .0
            .into_inner()
            .expect("focused field")
    })
}

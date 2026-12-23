//! Retain a view only while its element stays visible and its inputs stay equal.

use gpui::prelude::*;
use gpui::{AnyElement, App, Bounds, ElementId, Entity, Pixels, StyleRefinement, Window, canvas};
use std::rc::Rc;

pub(crate) struct Snapshot<T>(Rc<T>);

impl<T> Snapshot<T> {
    fn data(&self) -> &T {
        &self.0
    }
}

pub(crate) fn view<T: PartialEq + 'static>(
    key: ElementId,
    next: T,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Snapshot<T>> {
    window.with_global_id(key, |id, window| {
        window.with_element_state(id, |previous: Option<Entity<Snapshot<T>>>, _| {
            let view = previous
                .filter(|view| view.read(cx).data() == &next)
                .unwrap_or_else(|| cx.new(|_| Snapshot(Rc::new(next))));
            (view.clone(), view)
        })
    })
}

pub(crate) trait Image: PartialEq + 'static {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App);
}

pub(crate) fn prepare(
    image: impl Image,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let view = view("terminal-image".into(), image, window, cx);
    let mut child = view
        .cached(StyleRefinement::default().size_full())
        .into_any_element();
    child.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
    child
}

impl<T: Image> Render for Snapshot<T> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let image = Rc::clone(&self.0);
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| image.paint(bounds, window, cx),
        )
        .size_full()
    }
}

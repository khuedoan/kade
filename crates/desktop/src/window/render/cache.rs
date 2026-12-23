//! Retain a view only while its element stays visible and its inputs stay equal.

use gpui::prelude::*;
use gpui::{AnyElement, App, Bounds, ElementId, Entity, Pixels, StyleRefinement, Window, canvas};
use std::rc::Rc;

pub(crate) struct Snapshot<T>(Rc<T>);

pub(crate) trait Image: PartialEq + 'static {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App);
}

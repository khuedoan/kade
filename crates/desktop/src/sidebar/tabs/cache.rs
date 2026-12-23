//! Retain the scrollable tab list. The toolbar, search field and activity view
//! remain live. Metadata is borrowed until a change needs a new set of controls.

use super::rows::Rows;
#[cfg(feature = "scene")]
use crate::scene::Paints;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{AnyElement, Entity, Pixels, Point, StyleRefinement, WeakEntity, Window};

#[derive(PartialEq)]
struct Inputs<'sidebar> {
    rows: Rows<'sidebar>,
    ui: Ui,
    scale_bits: u32,
    offset: Option<Point<Pixels>>,
    reduce_motion: bool,
    #[cfg(feature = "scene")]
    paints: Option<Paints>,
}

struct List {
    owner: WeakEntity<Desktop>,
    inputs: Inputs<'static>,
}

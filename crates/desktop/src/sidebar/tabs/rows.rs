//! Project the visible rows before creating GPUI controls. The projection also
//! gives the scroll handle the selected child's index, including headings and gaps.

use super::sections::{Heading, Mode, Order};
use super::{host, tab};
use crate::components::chrome::{ActivityIndicator, metrics};
use gpui::prelude::*;
use std::borrow::Cow;

#[derive(PartialEq)]
enum Row<'sidebar> {
    Session {
        heading: Heading<'sidebar>,
        summary: Option<(ActivityIndicator, Cow<'sidebar, str>)>,
        separated: bool,
    },
    Tab(tab::Item<'sidebar>),
}

#[derive(PartialEq)]
struct Group<'sidebar> {
    host: host::Header,
    can_drop: bool,
    add_tab: bool,
    rows: Vec<Row<'sidebar>>,
}

#[derive(Default, PartialEq)]
pub(super) struct Rows<'sidebar> {
    groups: Vec<Group<'sidebar>>,
    viewport: (i32, i32),
    count: usize,
    pub(super) active: Option<usize>,
}

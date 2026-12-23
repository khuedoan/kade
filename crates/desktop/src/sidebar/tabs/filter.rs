use crate::components::chrome::{Pressable as _, metrics};
use gpui::prelude::*;

#[derive(Clone, Copy)]
pub(super) enum Search {
    Tabs,
    Activity,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Width {
    Full,
    Compact,
}

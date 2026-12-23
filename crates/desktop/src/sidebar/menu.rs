//! A host name isolates one host. Its trailing check changes one membership.
//! The same menu serves Tabs and Activity and uses the regular palette keys.

use crate::actions::{Command, Page, Palette, SidebarEntry};
use crate::components::chrome::{Pressable as _, metrics};
use crate::hosts::HostViewId;
use crate::sidebar::filter::{Choice, Filters};
use crate::theme::Ui;
use gpui::prelude::*;

struct Menu<'sidebar> {
    entries: &'sidebar [SidebarEntry],
    filters: &'sidebar Filters<HostViewId>,
    ui: Ui,
    selection: Option<usize>,
    height: f32,
}

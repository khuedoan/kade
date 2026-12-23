use gpui::{App, Global};

#[derive(Default)]
struct DockBadge {
    count: usize,
    pending: bool,
}

impl Global for DockBadge {}

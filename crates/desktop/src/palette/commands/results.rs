//! Preserve selection, duplicate labels and drag behavior while a list is on screen.

use crate::actions::{Command, Page, Palette, PaletteItems, PaneTarget};
use gpui::SharedString;

pub(super) struct Results {
    pub(super) entries: Vec<Entry>,
    pub(super) selected: Option<usize>,
    mode: Mode,
}

enum Mode {
    Browse,
    SearchCommands,
    Tabs { reorderable: bool },
}

pub(super) struct Entry {
    pub(super) command: Command,
    pub(super) label: SharedString,
    pub(super) hint: String,
    pub(super) duplicate: bool,
}

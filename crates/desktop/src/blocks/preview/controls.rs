use super::pdf::PageChange;
use super::{FileDrag, FilePane, FileView};
use crate::components::chrome::{Pressable as _, metrics};
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Context, Div, EntityId, Keystroke, Role, Stateful, div, px, rgb};
use kade_client::PaneId;
use kade_preview::navigation::{Selection, Step};

#[derive(Clone, Copy)]
enum Action {
    Close,
    OpenPane,
    Save,
    Open,
    File(Step),
    Page(Step),
}

#[derive(Clone, Copy)]
enum Surface {
    Preview,
    Pane(PaneId),
}

struct Controls<'a, 'view> {
    surface: Surface,
    selected: &'a Selection<FileView>,
    app: &'a Desktop,
    cx: &'a Context<'view, Desktop>,
}

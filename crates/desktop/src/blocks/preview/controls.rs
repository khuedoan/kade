use super::pdf::PageChange;
use super::{FileDrag, FilePane, FileView};
use crate::components::chrome::{Pressable as _, metrics};
use gpui::prelude::*;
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

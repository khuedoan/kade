use crate::hosts::HostViewId;
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{
    Anchor, Bounds, ClickEvent, Div, DragMoveEvent, MouseButton, MouseDownEvent, Pixels, Point,
    SharedString, Stateful, WeakEntity, Window, WindowId as NativeWindowId, anchored, div, point,
    px, rgb,
};
use kade_client::PaneId;
use kade_protocol::{SessionId, WindowId};
use std::cell::RefCell;
use std::rc::Rc;

pub(crate) struct DragLabel(pub(crate) SharedString, pub(crate) Ui);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabDrag {
    Fixed,
    Reorder,
    Detach,
}

#[derive(Clone)]
pub(crate) struct DraggedPane {
    ui: Ui,
    pub(crate) id: PaneId,
    name: SharedString,
    pub(crate) host: HostViewId,
    pub(crate) tab: WindowId,
    destination: Rc<RefCell<Option<PaneDropPreview>>>,
}

struct PaneDropPreview {
    bounds: Bounds<Pixels>,
    name: SharedString,
}

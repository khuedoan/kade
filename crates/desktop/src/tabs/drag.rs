use crate::hosts::HostViewId;
use crate::theme::Ui;
use crate::window::{Desktop, update_if_alive};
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

#[derive(Clone)]
pub(crate) struct TabTarget {
    pub(crate) host: WeakEntity<Desktop>,
    pub(crate) id: WindowId,
}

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

struct PanePreview {
    pane: DraggedPane,
    source: WeakEntity<Desktop>,
    window: NativeWindowId,
    offset: Point<Pixels>,
}

struct PaneDropPreview {
    bounds: Bounds<Pixels>,
    name: SharedString,
}

impl Desktop {
    pub(crate) fn drop_on_pane(
        &mut self,
        drag: &DraggedPane,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if drag.host == HostViewId::current(cx)
            && drag.tab == self.workspace.tabs().current().id
            && let Some(target) = self.pane_drop_at(drag.id, w, cx)
        {
            self.rearrange_panes(w, |app| {
                app.place_pane(drag.id, target.pane, target.placement, cx);
            });
        }
    }
}

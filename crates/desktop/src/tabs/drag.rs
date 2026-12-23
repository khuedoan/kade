use crate::components::chrome::metrics;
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

impl Render for DragLabel {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        beside_pointer(w.mouse_position(), drag_preview(self.1, self.0.clone()))
    }
}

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

fn beside_pointer(cursor: Point<Pixels>, card: Div) -> impl IntoElement {
    // Leave the target label visible. GPUI flips the offset at the window edges.
    anchored()
        .attach(
            Bounds::new(cursor, gpui::Size::default()),
            Anchor::BottomRight,
        )
        .offset(point(px(3. * metrics::STEP), px(5. * metrics::STEP)))
        .child(card)
}

fn drag_preview(ui: Ui, name: SharedString) -> Div {
    div()
        .max_w(px(200.))
        .truncate()
        .bg(rgb(ui.surface))
        .border_1()
        .border_color(rgb(ui.edge))
        .shadow_sm()
        .rounded_md()
        .px_2()
        .py_1()
        .text_sm()
        .text_color(rgb(ui.title))
        .child(name)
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

impl TabTarget {
    pub(crate) fn open_window(&self, app: &mut Desktop, cx: &mut Context<Desktop>) {
        if HostViewId::weak(&self.host) == HostViewId::current(cx) {
            app.open_tab_window_by_id(self.id, cx);
        } else if let Some(host) = app.machines.host_view(HostViewId::weak(&self.host), cx) {
            host.update(cx, |app, cx| app.open_tab_window_by_id(self.id, cx));
        }
    }
}

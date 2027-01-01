use crate::actions::{MenuTab, SessionTabs};
use crate::components::chrome::metrics;
use crate::hosts::HostViewId;
use crate::theme::Ui;
use crate::window::{Desktop, update_if_alive};
use crate::workspace::WorkspaceView;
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

impl Render for PanePreview {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.pane.ui;
        let cursor = w.mouse_position();

        let target = self.source.upgrade().and_then(|app| {
            let app = app.read(cx);
            if self.window != w.window_handle().window_id()
                || self.pane.tab != app.workspace.tabs().current().id
            {
                return None;
            }

            app.pane_drop_at(self.pane.id, w, cx)
        });

        let destination = self.pane.destination.borrow();
        let detail = target
            .as_ref()
            .map(|drop| drop.label().to_owned())
            .or_else(|| {
                destination
                    .as_ref()
                    .filter(|tab| tab.bounds.contains(&cursor))
                    .map(|tab| format!("Move to {}", tab.name))
            });

        let card = drag_preview(ui, self.pane.name.clone()).when_some(detail, |card, label| {
            card.child(
                div()
                    .text_xs()
                    .text_color(rgb(ui.text))
                    .truncate()
                    .child(label),
            )
        });

        div()
            .relative()
            .left(self.offset.x)
            .top(self.offset.y)
            .children(target.map(|drop| drop.highlight(cursor, ui.title)))
            .child(beside_pointer(cursor, card))
    }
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

    pub(crate) fn bind(
        self,
        row: Stateful<Div>,
        close: Option<Stateful<Div>>,
        label: SharedString,
        drag: TabDrag,
        ui: Ui,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let active = HostViewId::weak(&self.host) == HostViewId::current(cx);
        let target = self.id;
        let row = self.bind_actions(row, close, cx);
        let row = self.bind_drag(row, label.clone(), drag, ui, cx);
        if active {
            Self::bind_pane(row, target, label, ui, cx)
        } else {
            row
        }
    }

    fn bind_actions(
        &self,
        row: Stateful<Div>,
        close: Option<Stateful<Div>>,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let host = HostViewId::weak(&self.host);
        let target = MenuTab {
            other_host: (host != HostViewId::current(cx)).then_some(host),
            id: self.id,
        };
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |app, event: &MouseDownEvent, w, cx| {
                if target.owner(app, cx).is_none() {
                    return;
                }

                cx.stop_propagation();
                app.workspace.remember_focus(&app.machines, w, cx);
                app.overlay.open_tab_actions(
                    &mut app.workspace,
                    &mut app.input,
                    target,
                    event.position,
                );
                cx.notify();
            }),
        )
        .on_aux_click(cx.listener(move |app, event: &ClickEvent, w, cx| {
            if event.is_middle_click() {
                cx.stop_propagation();
                target.close(app, w, cx);
            }
        }))
        .when_some(close, |row, button| {
            row.child(
                button
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |app, event: &ClickEvent, w, cx| {
                        cx.stop_propagation();
                        if event.standard_click() {
                            target.close(app, w, cx);
                        }
                    })),
            )
        })
    }

    fn bind_drag(
        self,
        row: Stateful<Div>,
        name: SharedString,
        drag: TabDrag,
        ui: Ui,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let host = HostViewId::weak(&self.host);
        let active = host == HostViewId::current(cx);
        let target = self.id;
        let owner = self.host.clone();
        row.can_drop(move |value, _, cx| {
            let Some(view) = owner.upgrade() else {
                return false;
            };
            let workspace = &view.read(cx).workspace;
            if let Some(pane) = value.downcast_ref::<DraggedPane>() {
                return active
                    && pane.host == host
                    && workspace.resolve_pane_move(pane.id, target).is_some();
            }
            drag != TabDrag::Fixed
                && value.downcast_ref::<Self>().is_some_and(|tab| {
                    HostViewId::weak(&tab.host) == host
                        && workspace.reorder_target(&[tab.id], target).is_some()
                })
        })
        .when(drag != TabDrag::Fixed, |row| {
            let active = cx.weak_entity();
            let destination = self.host.clone();
            row.on_drag(self, move |tab, _, _, cx| {
                let preview = cx.new(|_| DragLabel(name.clone(), ui));
                if drag == TabDrag::Detach {
                    update_if_alive(&active, cx, |app, _| {
                        app.input.drag.window = Some((tab.clone(), preview.downgrade()));
                    });
                }
                preview
            })
            .drag_over::<Self>(move |style, _, _, _| style.bg(rgb(ui.selection)))
            .on_drop(move |tab: &Self, _, cx| {
                if tab.host == destination {
                    update_if_alive(&destination, cx, |app, cx| {
                        app.workspace
                            .drop_tabs(&mut app.feedback, &[tab.id], tab.id, target);
                        cx.notify();
                    });
                }
            })
        })
    }

    fn bind_pane(
        row: Stateful<Div>,
        target: WindowId,
        label: SharedString,
        ui: Ui,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        row.drag_over::<DraggedPane>(move |style, _, _, _| {
            style
                .bg(rgb(ui.selection))
                .border_1()
                .border_color(rgb(ui.accent))
        })
        .on_drag_move(
            cx.listener(move |app, event: &DragMoveEvent<DraggedPane>, w, cx| {
                let pane = event.drag(cx);
                if pane.host != HostViewId::current(cx) {
                    return;
                }

                let mut preview = pane.destination.borrow_mut();
                if event.bounds.contains(&event.event.position)
                    && app.workspace.resolve_pane_move(pane.id, target).is_some()
                {
                    if preview
                        .as_ref()
                        .is_none_or(|preview| preview.bounds != event.bounds)
                    {
                        *preview = Some(PaneDropPreview {
                            bounds: event.bounds,
                            name: label.clone(),
                        });
                        w.refresh();
                    }
                } else if preview
                    .as_ref()
                    .is_some_and(|preview| preview.bounds == event.bounds)
                {
                    *preview = None;
                    w.refresh();
                }
            }),
        )
        .on_drop(cx.listener(move |app, pane: &DraggedPane, _, cx| {
            if pane.host == HostViewId::current(cx)
                && let Some(change) = app.workspace.resolve_pane_move(pane.id, target)
            {
                app.move_pane(&change, cx);
            }
            cx.notify();
        }))
    }
}

impl Desktop {
    pub(crate) fn session_drop_target(
        &self,
        header: Stateful<Div>,
        owner: &WeakEntity<Self>,
        session: Option<SessionId>,
    ) -> Stateful<Div> {
        let view = owner.clone();
        let destination = owner.clone();
        let ui = self.settings.ui();

        header
            .can_drop(move |value, _, cx| {
                value.downcast_ref::<TabTarget>().is_some_and(|tab| {
                    tab.host == view
                        && view.upgrade().is_some_and(|app| {
                            app.read(cx)
                                .workspace
                                .session_drop(tab.id, session)
                                .is_some()
                        })
                })
            })
            .drag_over::<TabTarget>(move |style, _, _, _| {
                style.bg(rgb(ui.selection)).rounded_full()
            })
            .on_drop(move |tab: &TabTarget, _, cx| {
                if tab.host == destination {
                    update_if_alive(&destination, cx, |app, cx| {
                        if let Some(tabs) = app.workspace.session_drop(tab.id, session) {
                            app.workspace
                                .assign_session(&mut app.feedback, tabs, session);
                            cx.notify();
                        }
                    });
                }
            })
    }

    pub(crate) fn open_pane_drop_picker(
        &mut self,
        event: &DragMoveEvent<DraggedPane>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay.palette.is_none()
            && self.workspace.has_tab_drop_targets()
            && event.bounds.contains(&event.event.position)
            && event.drag(cx).host == HostViewId::current(cx)
        {
            self.open_tab_picker(None, cx);
            cx.notify();
        }
    }
}

impl WorkspaceView {
    pub(crate) fn draggable_pane(
        &self,
        ui: Ui,
        row: Stateful<Div>,
        id: PaneId,
        name: SharedString,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        let source = cx.weak_entity();
        row.on_drag(
            DraggedPane {
                ui,
                id,
                name,
                host: HostViewId::current(cx),
                tab: self.tabs().current().id,
                destination: Rc::default(),
            },
            move |pane, offset, w, cx| {
                update_if_alive(&source, cx, |app, _| app.input.pointer.pending_link = None);
                cx.new(|_| PanePreview {
                    pane: pane.clone(),
                    window: w.window_handle().window_id(),
                    source: source.clone(),
                    offset,
                })
            },
        )
    }

    fn session_drop(&self, tab: WindowId, destination: Option<SessionId>) -> Option<Vec<WindowId>> {
        if destination.is_some_and(|id| self.catalog().session_name(id).is_none()) {
            return None;
        }

        if self.catalog().live_window(tab)?.session == destination {
            return None;
        }

        self.session_selection(&SessionTabs::Marked(vec![tab]))
    }
}

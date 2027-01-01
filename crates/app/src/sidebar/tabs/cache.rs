//! Retain the scrollable tab list. The toolbar, search field and activity view
//! remain live. Metadata is borrowed until a change needs a new set of controls.

use super::rows::Rows;
use crate::components::chrome;
#[cfg(feature = "scene")]
use crate::scene::Paints;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{AnyElement, Entity, Pixels, Point, StyleRefinement, WeakEntity, Window};

#[derive(PartialEq)]
struct Inputs<'sidebar> {
    rows: Rows<'sidebar>,
    ui: Ui,
    scale_bits: u32,
    offset: Option<Point<Pixels>>,
    reduce_motion: bool,
    #[cfg(feature = "scene")]
    paints: Option<Paints>,
}

impl Inputs<'_> {
    fn into_owned(self) -> Inputs<'static> {
        Inputs {
            rows: self.rows.into_owned(),
            ui: self.ui,
            scale_bits: self.scale_bits,
            offset: self.offset,
            reduce_motion: self.reduce_motion,
            #[cfg(feature = "scene")]
            paints: self.paints,
        }
    }
}

struct List {
    owner: WeakEntity<Desktop>,
    inputs: Inputs<'static>,
}

impl Render for List {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return chrome::tab_list();
        };
        owner.update(cx, |app, cx| {
            self.inputs.rows.render(app, self.inputs.ui, cx)
        })
    }
}

pub(super) fn list(
    app: &mut Desktop,
    ui: Ui,
    window: &mut Window,
    cx: &mut Context<Desktop>,
) -> AnyElement {
    window.with_global_id("sidebar-list".into(), |id, window| {
        window.with_element_state(id, |previous: Option<Entity<List>>, window| {
            let query = app.machines.sidebar_filter(cx).trim().to_lowercase();
            let next = Inputs {
                rows: Rows::collect(app, &query, app.dims(window, cx), cx),
                ui,
                scale_bits: window.scale_factor().to_bits(),
                offset: app
                    .machines
                    .host_state(cx)
                    .map(|hosts| hosts.tab_scroll.offset()),
                reduce_motion: cx.reduce_motion(),
                #[cfg(feature = "scene")]
                paints: app.workspace.surface_paints(),
            };

            // GPUI tracks presses and drags by entity ID, even across a title change.
            let present = previous.is_some();
            let (view, changed) = if let Some(view) = previous {
                let changed = view.read(cx).inputs != next;
                if changed {
                    let inputs = next.into_owned();
                    view.update(cx, |list, _| list.inputs = inputs);
                }
                (view, changed)
            } else {
                let inputs = next.into_owned();
                let owner = cx.weak_entity();
                (cx.new(|_| List { owner, inputs }), false)
            };

            let active = app.workspace.tabs().current().id;
            let reveal = app.sidebar.tab_to_reveal(
                active,
                view.read(cx).inputs.rows.active,
                window.viewport_size().height,
            );
            if let Some(row) = reveal
                && let Some(hosts) = app.machines.host_state(cx)
            {
                hosts.tab_scroll.scroll_to_item(row);
            }

            // This GPUI version replays pixels and listeners, but an active
            // accessibility tree needs each row to register on every draw.
            let live = window.is_a11y_active() || changed || (present && reveal.is_some());
            let element = if live {
                view.clone().into_any_element()
            } else {
                view.clone()
                    .cached(StyleRefinement::default().flex_1().min_h_0())
                    .into_any_element()
            };
            (element, view)
        })
    })
}

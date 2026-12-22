//! Mark a freshly painted scene once. Re-presenting it keeps the same pixels
//! and ID. The canvas never schedules a frame or installs a hitbox.

use super::scene;
use gpui::prelude::*;
use gpui::{App, Bounds, Div, Global, Window, canvas, fill, point, px, rgb, size};
use std::cell::Cell;
use std::env;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

pub(super) struct Paint {
    pub id: u32,
    pub at: Instant,
}

struct Marker {
    last: Cell<u32>,
    events: Sender<Paint>,
}

impl Global for Marker {}

pub(super) fn install(cx: &mut App) -> Option<Receiver<Paint>> {
    if env::var_os(scene::ENABLE).as_deref()? != "1" {
        return None;
    }

    let (events, receiver) = mpsc::channel();
    cx.set_global(Marker {
        last: Cell::new(0),
        events,
    });
    Some(receiver)
}

pub(crate) fn overlay(root: Div, cx: &App) -> Div {
    if !cx.has_global::<Marker>() {
        return root;
    }

    root.child(
        canvas(
            |_, _, _| (),
            |_, (), window, cx| cx.global::<Marker>().paint(window),
        )
        .absolute()
        .inset_0(),
    )
}

impl Marker {
    fn paint(&self, window: &mut Window) {
        let Some(id) = self.last.get().checked_add(1) else {
            return;
        };
        self.last.set(id);
        if self
            .events
            .send(Paint {
                id,
                at: Instant::now(),
            })
            .is_err()
        {
            return;
        }

        let scale = window.scale_factor();
        let width = (f32::from(window.viewport_size().width) * scale).round();
        let mut x = (width * 0.5).floor() - f32::from(scene::WIDTH / 2);
        let y = px(f32::from(scene::TOP) / scale);
        let side = px(f32::from(scene::SIDE) / scale);

        for gray in scene::swatches(id) {
            let bounds = Bounds::new(point(px(x / scale), y), size(side, side));
            let color = u32::from_be_bytes([0, gray, gray, gray]);
            window.paint_quad(fill(bounds, rgb(color)));
            x += f32::from(scene::SIDE);
        }
    }
}

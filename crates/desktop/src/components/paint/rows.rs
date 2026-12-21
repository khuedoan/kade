//! Keep fitted glyph positions for rows that survive the next frame.
//!
//! GPUI keeps this state with the viewport. A row can move during a scroll,
//! so its vertical position is never part of its identity.

use super::{PaneStyle, TextLayers, Viewport, grid};
use gpui::Window;
use kade_terminal::Row;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;
use std::{iter, mem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Layers {
    PerSpan,
    Shared,
}

impl Layers {
    fn for_row(row: &Row) -> Self {
        if row
            .spans()
            .iter()
            .all(|span| span.text.is_ascii() && !span.italic && span.decoration.is_none())
        {
            Self::Shared
        } else {
            Self::PerSpan
        }
    }
}

pub(super) fn paint(
    viewport: &Viewport,
    style: PaneStyle,
    window: &mut Window,
    mut draw: impl FnMut(u16, &Row, &mut [grid::Slot], Layers, &mut Window),
) {
    let mut visible = viewport
        .screen
        .paint_rows(style.scroll_offset > 0.)
        .filter(|(_, row)| !row.spans().is_empty())
        .peekable();

    let Some((first_y, first)) = visible.next() else {
        return;
    };

    if visible.peek().is_none() {
        draw(first_y, first, &mut [], Layers::PerSpan, window);
        return;
    }

    window.with_element_state(&viewport.id, |state: Option<Rows>, window| {
        let mut rows = state.unwrap_or_default();
        let visible = iter::once((first_y, first)).chain(visible);
        match style.text_layers {
            #[cfg(feature = "visual-tests")]
            TextLayers::PerSpan => {
                for (y, row) in visible {
                    draw(y, row, rows.slots(row), Layers::PerSpan, window);
                }
            }
            TextLayers::GroupPlainRows => {
                paint_grouped(visible, window, |y, row, layers, window| {
                    draw(y, row, rows.slots(row), layers, window);
                });
            }
        }

        rows.finish();
        ((), rows)
    });
}

fn paint_grouped<'a>(
    visible: impl Iterator<Item = (u16, &'a Arc<Row>)>,
    window: &mut Window,
    mut draw: impl FnMut(u16, &Arc<Row>, Layers, &mut Window),
) {
    let mut visible = visible.peekable();
    while let Some((y, row)) = visible.next() {
        let layers = Layers::for_row(row);
        match layers {
            Layers::PerSpan => draw(y, row, layers, window),
            Layers::Shared => window.paint_layer(|window| {
                draw(y, row, layers, window);
                while let Some((y, row)) =
                    visible.next_if(|(_, row)| Layers::for_row(row) == Layers::Shared)
                {
                    draw(y, row, layers, window);
                }
            }),
        }
    }
}

#[derive(Default)]
struct Rows {
    visible: HashMap<*const Row, Saved>,
}

struct Saved {
    row: Arc<Row>,
    slots: Option<Box<[grid::Slot]>>,
    drawn: bool,
}

impl Rows {
    fn slots(&mut self, row: &Arc<Row>) -> &mut [grid::Slot] {
        let saved = match self.visible.entry(Arc::as_ptr(row)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                entry.insert(Saved {
                    row: Arc::clone(row),
                    slots: None,
                    drawn: true,
                });
                return &mut [];
            }
        };

        saved.drawn = true;
        saved.slots.get_or_insert_with(|| {
            let spans = saved.row.spans();
            if spans.iter().any(grid::needs_fit) {
                spans.iter().map(|_| grid::Slot::default()).collect()
            } else {
                Box::default()
            }
        })
    }

    fn finish(&mut self) {
        self.visible.retain(|_, saved| mem::take(&mut saved.drawn));
    }
}

use super::{FieldOwner, FieldRef, Layout};
use crate::platform::text::utf16_byte_range;
use crate::query::{Drag, Edit, InputSession, Privacy, Query};
use gpui::{
    App, Bounds, ClipboardItem, InputHandler, Pixels, Point, UTF16Selection, WeakEntity, Window,
};
use std::ops::Range;
use std::rc::Rc;

pub(super) struct Handler<V: FieldOwner> {
    pub(super) view: WeakEntity<V>,
    pub(super) field: V::Field,
    pub(super) session: InputSession,
    pub(super) layout: Rc<Layout>,
}

fn utf16_range(text: &str, range: Range<usize>) -> Range<usize> {
    let start = text[..range.start].encode_utf16().count();
    start..start + text[range].encode_utf16().count()
}

impl<V: FieldOwner> Handler<V> {
    fn active<'a>(&self, view: &'a V, window: &Window) -> Option<FieldRef<'a>> {
        view.field_ref(self.field)
            .filter(|field| field.focus.is_focused(window) && self.session == field.query.session())
    }

    fn read<R>(&self, window: &Window, cx: &App, f: impl FnOnce(&Query) -> R) -> Option<R> {
        let view = self.view.upgrade()?;
        Some(f(self.active(view.read(cx), window)?.query))
    }

    fn edit(&self, edit: Edit<'_>, window: &Window, cx: &mut App) {
        drop(self.view.update(cx, |view, cx| {
            if self.active(view, window).is_some() {
                view.edit(self.field, edit, cx);
                window.invalidate_character_coordinates();
            }
        }));
    }

    pub(super) fn track_drag(&self, point: Option<Point<Pixels>>, window: &Window, cx: &mut App) {
        drop(self.view.update(cx, |view, cx| {
            let Some(field) = self.active(view, window) else {
                return;
            };
            let Some(drag) = field.query.drag() else {
                return;
            };
            let edit = match (point, drag) {
                (Some(point), Drag::Characters) => Edit::Drag(self.layout.index(point)),
                (Some(point), Drag::Words(_)) => Edit::Drag(self.layout.glyph(point)),
                (None, _) => Edit::Release,
            };
            let focus = field.focus.clone();
            view.edit(self.field, edit, cx);
            window.notify_text_selection_changed(&focus);
            window.invalidate_character_coordinates();
            cx.stop_propagation();
        }));
    }
}

impl<V: FieldOwner> InputHandler for Handler<V> {
    fn accepts_text_input(&mut self, window: &mut Window, cx: &mut App) -> bool {
        self.read(window, cx, |_| ()).is_some()
    }

    fn prefers_ime_for_printable_keys(&mut self, window: &mut Window, cx: &mut App) -> bool {
        self.accepts_text_input(window, cx)
    }

    fn text_length_utf16(&mut self, window: &mut Window, cx: &mut App) -> Option<usize> {
        self.read(window, cx, |query| query.display().encode_utf16().count())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        self.read(window, cx, |query| {
            let selection = query.visible_selection();
            UTF16Selection {
                reversed: query.cursor() < selection.end,
                range: utf16_range(query.display(), selection),
            }
        })
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.read(window, cx, |query| {
            Some(utf16_range(query.display(), query.marked_range()?))
        })?
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut App) {
        self.edit(Edit::Select(range), window, cx);
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        let view = self.view.upgrade()?;
        let field = self.active(view.read(cx), window)?;
        if field.privacy == Privacy::Private {
            return None;
        }
        let text = field.query.display();
        let bytes = utf16_byte_range(text, range.clone())?;
        *actual = Some(range);
        Some(text[bytes].to_owned())
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.edit(Edit::Commit { range, text }, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.edit(
            Edit::Mark {
                range,
                text,
                selection,
            },
            window,
            cx,
        );
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        self.edit(Edit::Cancel, window, cx);
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut App) {
        if let Some(text) = item.text() {
            self.edit(Edit::Paste(text), window, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        self.read(window, cx, |query| {
            let range = utf16_byte_range(query.display(), range)?;
            Some(self.layout.bounds_for(range))
        })?
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        self.read(window, cx, |query| {
            let text = query.display();
            let index = text.floor_char_boundary(self.layout.index(point).min(text.len()));
            text[..index].encode_utf16().count()
        })
    }

    fn element_bounds(&mut self, window: &mut Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        self.read(window, cx, |_| self.layout.bounds)
    }
}

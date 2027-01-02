mod input;
mod key;
#[cfg(all(test, feature = "visual-tests"))]
pub(crate) mod probe;

use self::input::Handler;
pub(crate) use self::key::key;
use crate::actions::Palette;
use crate::components;
use crate::query::{Edit, InputSession, Privacy, Query, Selection};
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{
    App, Bounds, Canvas, ClipboardItem, ContentMask, Context, CursorStyle, FocusHandle, Hitbox,
    HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Role,
    ShapedLine, SharedString, TextRun, UnderlineStyle, canvas, div, fill, point, px, rgb, rgba,
    size,
};
use std::ops::Range;
use std::rc::Rc;

pub(crate) struct FieldRef<'a> {
    pub(crate) query: &'a Query,
    pub(crate) focus: &'a FocusHandle,
    pub(crate) privacy: Privacy,
}

pub(crate) trait FieldOwner: Sized + 'static {
    type Field: Copy;
    fn field_ref(&self, field: Self::Field) -> Option<FieldRef<'_>>;
    fn edit(&mut self, field: Self::Field, edit: Edit<'_>, cx: &mut Context<Self>);

    fn copy(&self, text: String, cx: &App) {
        cx.write_clipboard(
            gpui::ClipboardKind::Standard,
            ClipboardItem::new_string(text),
        );
    }

    fn paste(&self, cx: &App) -> Option<String> {
        cx.read_clipboard(gpui::ClipboardKind::Standard)?.text()
    }
}

pub(crate) fn editor(
    id: &'static str,
    label: &str,
    placeholder: &str,
    ui: Ui,
    palette: &Palette,
    cx: &Context<Desktop>,
) -> gpui::Stateful<gpui::Div> {
    let masked = palette.masks_input();
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::TextInput)
        .aria_label(label.to_owned())
        .when(!masked, |field| {
            field.aria_value(palette.query.display().to_owned())
        })
        .flex_1()
        .min_w_0()
        .text_color(rgb(ui.text))
        .child(layer(ui, (), &palette.query, placeholder, masked, cx))
}

pub(crate) fn menu_input(focus: &FocusHandle, query: &Query, cx: &Context<Desktop>) -> Canvas<()> {
    let focus = focus.clone();
    let view = cx.weak_entity();
    let session = query.session();

    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let layout = Rc::new(Layout {
                line: ShapedLine::default(),
                bounds,
                origin: bounds.origin,
                empty: true,
            });
            register(
                &focus,
                || Handler {
                    view: view.clone(),
                    field: (),
                    session,
                    layout: Rc::clone(&layout),
                },
                window,
                cx,
            );
        },
    )
    .absolute()
    .w_full()
    .h(px(20.))
}

fn register<V: FieldOwner>(
    focus: &FocusHandle,
    handler: impl Fn() -> Handler<V>,
    window: &mut gpui::Window,
    cx: &App,
) {
    if focus.is_focused(window) {
        #[cfg(all(test, feature = "visual-tests"))]
        probe::record(&handler, cx);
        window.handle_input(focus, handler(), cx);
    }
}

struct Layout {
    line: ShapedLine,
    bounds: Bounds<Pixels>,
    origin: Point<Pixels>,
    empty: bool,
}

impl Layout {
    fn field(
        line: ShapedLine,
        bounds: Bounds<Pixels>,
        empty: bool,
        session: InputSession,
        cursor: usize,
        window: &mut gpui::Window,
    ) -> Self {
        let caret = line.x_for_index(cursor);
        let width = (bounds.size.width - px(3.)).max(px(0.));
        let offset = window.with_global_id("field-scroll".into(), |id, window| {
            window.with_element_state(id, |previous: Option<(InputSession, Pixels)>, _| {
                let last = previous
                    .filter(|(owner, _)| *owner == session)
                    .map_or(px(0.), |(_, offset)| offset);
                let offset = last
                    .clamp(caret - width, caret)
                    .min(line.width - width)
                    .max(px(0.));
                (offset, (session, offset))
            })
        });
        Self {
            line,
            bounds,
            origin: point(bounds.left() - offset, bounds.top()),
            empty,
        }
    }

    fn paint(
        &self,
        ui: Ui,
        selection: Option<Range<usize>>,
        preedit: Option<Range<usize>>,
        window: &mut gpui::Window,
        cx: &mut App,
    ) {
        window.with_content_mask(
            Some(ContentMask {
                bounds: self.bounds,
            }),
            |window| {
                if let Some(range) = &selection
                    && !range.is_empty()
                {
                    window.paint_quad(fill(
                        self.bounds_for(range.clone()),
                        rgba((ui.accent << 8) | 0x55),
                    ));
                }
                components::paint_line(
                    &self.line,
                    self.origin,
                    self.bounds.size.height,
                    window,
                    cx,
                );
                if let Some(range) = preedit {
                    let mark = self.bounds_for(range);
                    window.paint_underline(
                        mark.bottom_left(),
                        mark.size.width,
                        &UnderlineStyle {
                            thickness: px(1.),
                            color: Some(rgb(ui.accent).into()),
                            wavy: false,
                        },
                    );
                }
                if let Some(range) = selection
                    && range.is_empty()
                {
                    window.paint_quad(fill(self.bounds_for(range), rgb(ui.accent)));
                }
            },
        );
    }

    fn index(&self, point: Point<Pixels>) -> usize {
        if self.empty {
            return 0;
        }
        let x = point.x - self.origin.x;
        let index = self.line.closest_index_for_x(x);
        if index == self.line.len
            && let Some(start) = self.line.index_for_x(x)
            && x - self.line.x_for_index(start) < self.line.width - x
        {
            return start;
        }
        index
    }

    fn glyph(&self, point: Point<Pixels>) -> usize {
        self.line
            .index_for_x(point.x - self.origin.x)
            .unwrap_or(self.line.len)
    }

    fn bounds_for(&self, range: Range<usize>) -> Bounds<Pixels> {
        let x = |index| {
            (self.origin.x + self.line.x_for_index(index)).clamp(
                self.bounds.left(),
                self.bounds.right().max(self.bounds.left()),
            )
        };
        let (a, b) = (x(range.start), x(range.end));
        Bounds::new(
            point(a.min(b), self.bounds.top() + px(2.)),
            size((a - b).abs().max(px(1.)), self.bounds.size.height - px(4.)),
        )
    }
}

pub(crate) fn layer<V: FieldOwner>(
    ui: Ui,
    field: V::Field,
    query: &Query,
    placeholder: &str,
    masked: bool,
    cx: &Context<V>,
) -> Canvas<Hitbox> {
    let empty = query.display().is_empty();
    let text = if empty {
        SharedString::new(placeholder)
    } else if masked {
        SharedString::from("*".repeat(query.display().len()))
    } else {
        SharedString::new(query.display())
    };
    let cursor = query.cursor();
    let selection = query.visible_selection();
    let preedit = query.marked_range();
    let view = cx.weak_entity();
    let session = query.session();

    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            let focus = view.upgrade().and_then(|entity| {
                let active = entity.read(cx).field_ref(field)?;
                (session == active.query.session()).then(|| active.focus.clone())
            });
            let focused = focus
                .as_ref()
                .is_some_and(|handle| handle.is_focused(window));
            let style = window.text_style();
            let font_size = style.font_size.to_pixels(window.rem_size());
            let run = TextRun {
                len: text.len(),
                font: style.font(),
                color: rgb(if empty { ui.muted } else { ui.text }).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(text, font_size, &[run], None);
            let layout = Rc::new(Layout::field(line, bounds, empty, session, cursor, window));

            layout.paint(
                ui,
                focused.then_some(selection),
                preedit.filter(|_| focused),
                window,
                cx,
            );

            let Some(focus) = focus else { return };
            let handler = || Handler {
                view: view.clone(),
                field,
                session,
                layout: Rc::clone(&layout),
            };
            register(&focus, handler, window, cx);
            window.set_cursor_style(CursorStyle::IBeam, &hitbox);
            let drag = handler();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.capture() && event.dragging() {
                    drag.track_drag(Some(event.position), window, cx);
                }
            });
            let release = handler();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase.capture() && event.button == MouseButton::Left {
                    release.track_drag(None, window, cx);
                }
            });
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if !phase.bubble()
                    || event.button != MouseButton::Left
                    || !hitbox.is_hovered(window)
                {
                    return;
                }
                let edit = match event.click_count {
                    2 if !masked => Edit::PressWord(layout.glyph(event.position)),
                    2.. => Edit::SelectAll,
                    _ => Edit::Press(
                        layout.index(event.position),
                        Selection::from_shift(event.modifiers.shift),
                    ),
                };
                drop(view.update(cx, |view, cx| {
                    if view
                        .field_ref(field)
                        .is_some_and(|active| session == active.query.session())
                    {
                        focus.focus(window, cx);
                        view.edit(field, edit, cx);
                        window.notify_text_selection_changed(&focus);
                        window.invalidate_character_coordinates();
                    }
                }));
                cx.stop_propagation();
            });
        },
    )
    .w_full()
    .h(px(20.))
}

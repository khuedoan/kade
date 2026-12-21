mod activity;
/// Shared dimensions for workspace controls, pane frames and labels.
pub mod metrics;

pub(crate) use self::activity::{ActivityIndicator, tab_chevron};
pub(crate) use self::metrics::{HEADER_HEIGHT as PANE_HEADER_HEIGHT, PANE_RADIUS};

use crate::components::{buttons, navigation};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, BoxShadow, ClickEvent, ContentMask, Div, Edges, ElementId, FontWeight,
    HighlightStyle, MouseButton, PathBuilder, Pixels, Point, Rgba, Role, SharedString, Stateful,
    StyledText, Window, canvas, div, fill, point, px, rgb, svg, transparent_black,
};
use kade_config::theme::{Ui, readable_accent};
use std::array;
use std::rc::Rc;
use std::sync::LazyLock;

/// Activate a control once from a pointer press or a keyboard click.
pub(crate) trait Pressable: StatefulInteractiveElement + Sized {
    /// Use a completed click when the pointer can also start a drag.
    #[must_use]
    fn on_press_unless(
        self,
        needs_release: bool,
        action: impl Fn(&Option<Point<Pixels>>, &mut Window, &mut App) + 'static,
    ) -> Self {
        if needs_release {
            self.on_click(move |_, window, cx| action(&None, window, cx))
        } else {
            self.on_press(action)
        }
    }

    /// Activate on primary button down with the pointer position. Keyboard activation supplies
    /// no position.
    #[must_use]
    fn on_press(
        self,
        action: impl Fn(&Option<Point<Pixels>>, &mut Window, &mut App) + 'static,
    ) -> Self {
        let action = Rc::new(action);
        let keyboard_action = Rc::clone(&action);

        self.on_mouse_down(MouseButton::Left, move |event, window, cx| {
            cx.stop_propagation();
            action(&Some(event.position), window, cx);
        })
        .on_click(move |event, window, cx| {
            if matches!(event, ClickEvent::Keyboard(_)) {
                keyboard_action(&None, window, cx);
            }
        })
    }
}

impl<T: StatefulInteractiveElement> Pressable for T {}

/// Windows narrower than this many logical pixels use the compact layout.
pub(crate) const COMPACT_WIDTH: i32 = 720;
/// Height reserved below the compact grid for pane navigation.
pub(crate) const PANE_RAIL_HEIGHT: f32 = 12. * metrics::STEP;
/// Diameter of the Add and More buttons in the compact pane rail.
pub(crate) const PANE_RAIL_BUTTON: f32 = PANE_RAIL_HEIGHT - metrics::STEP;
/// Height reserved above the compact grid for workspace controls.
pub(crate) const COMPACT_TOOLBAR_HEIGHT: f32 = 14. * metrics::STEP;

/// Build a toolbar button that highlights its background on hover.
pub(super) fn toolbar_button(
    ui: Ui,
    id: impl Into<ElementId>,
    icon: &'static str,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    icon_button(ui, id, icon, label).hover(|style| style.bg(rgb(ui.surface)))
}

/// Build an accessible icon button. The caller supplies its hover style.
pub(super) fn icon_button(
    ui: Ui,
    id: impl Into<ElementId>,
    icon: &'static str,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .size(px(metrics::BUTTON))
        .rounded_full()
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .child(
            svg()
                .path(icon)
                .size(px(metrics::ICON))
                .text_color(rgb(ui.muted)),
        )
}

/// Wrap a docked pane in a frame that reflects its focus state.
#[must_use]
pub(crate) fn pane_card(ui: Ui, pane: Div, focused: bool) -> Div {
    let outline = if focused {
        ui.focus
    } else {
        u32::from(rgb(ui.canvas).blend(rgb(ui.edge).opacity(0.75))) >> 8
    };

    card(pane, ui.canvas, Some(outline), Edges::default())
}

/// Cast one shadow around the whole floating group, including its split panes.
#[must_use]
pub(crate) fn floating_shadow(ui: Ui, group: Div) -> Div {
    let opacity = if gpui::Hsla::from(rgb(ui.chrome)).l < 0.5 {
        0.52
    } else {
        0.22
    };
    let shadow =
        BoxShadow::new(px(0.), px(5.), gpui::hsla(0., 0., 0., opacity)).blur_radius(px(18.));

    group.rounded(px(PANE_RADIUS)).shadow(vec![shadow])
}

/// Draw one floating pane. Joined edges meet a sibling in the same group.
#[must_use]
pub(crate) fn floating_card(ui: Ui, pane: Div, highlight: bool, joined: Edges<bool>) -> Div {
    let edge = if highlight { ui.focus } else { ui.edge };
    card(pane.occlude(), ui.canvas, Some(edge), joined)
}

/// Show the drop destination inside the pane without changing its hit area.
#[must_use]
pub(crate) fn pane_drop_highlight(bounds: Bounds<Pixels>, color: u32, joined: Edges<bool>) -> Div {
    let area = bounds.inset(px(metrics::DROP_INSET));
    if area.is_empty() {
        return div().absolute();
    }

    div()
        .absolute()
        .left(area.left())
        .top(area.top())
        .w(area.size.width)
        .h(area.size.height)
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    let color = rgb(color);
                    let radius = px(metrics::pane_radius(metrics::DROP_INSET))
                        .min(bounds.size.width / 2.)
                        .min(bounds.size.height / 2.);
                    paint_panel(bounds, radius, color.opacity(0.11), joined, window);

                    let stroke = px(metrics::BORDER);
                    let line = bounds.inset(stroke / 2.);
                    if !line.is_empty() {
                        let radius = radius - stroke / 2.;
                        let mut path = PathBuilder::stroke(stroke);
                        path.move_to(point(line.left() + radius, line.top()));

                        for ((center, r), arc) in panel_corners(line, radius, joined)
                            .into_iter()
                            .zip(CORNERS.iter())
                        {
                            if r == px(0.) {
                                path.line_to(center);
                            } else {
                                append_corner(&mut path, center, r, arc);
                            }
                        }

                        paint_closed_path(path, color.opacity(0.35), window);
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
}

/// Build a raised surface with the supplied RGB background.
#[must_use]
pub(crate) fn dialog(ui: Ui, background: u32) -> Div {
    card(
        div().rounded(px(PANE_RADIUS)).shadow_lg(),
        background,
        Some(ui.edge),
        Edges::default(),
    )
}

fn card(surface: Div, background: u32, outline: Option<u32>, joined: Edges<bool>) -> Div {
    let radius = px(PANE_RADIUS);
    let border = px(metrics::BORDER);

    surface.bg(transparent_black()).p(border).child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                if let Some(color) = outline {
                    paint_panel(bounds, radius, rgb(color), joined, window);

                    paint_panel(
                        interior(bounds, border, joined),
                        px(metrics::pane_radius(f32::from(border))),
                        rgb(background),
                        joined,
                        window,
                    );
                } else {
                    paint_squircle(bounds, radius, rgb(background), window);
                }
            },
        )
        .absolute()
        .inset_0(),
    )
}

fn interior(bounds: Bounds<Pixels>, stroke: Pixels, joined: Edges<bool>) -> Bounds<Pixels> {
    let mut inner = bounds.inset(stroke);
    if joined.right {
        inner.size.width += stroke;
    }
    if joined.bottom {
        inner.size.height += stroke;
    }

    inner
}

fn panel_frame(bounds: Bounds<Pixels>, radius: Pixels, joined: Edges<bool>) -> Bounds<Pixels> {
    let extend = |edge| if edge { radius } else { px(0.) };
    Bounds::from_corners(
        bounds.origin - point(extend(joined.left), extend(joined.top)),
        bounds.bottom_right() + point(extend(joined.right), extend(joined.bottom)),
    )
}

fn paint_panel(
    bounds: Bounds<Pixels>,
    radius: Pixels,
    color: Rgba,
    joined: Edges<bool>,
    window: &mut Window,
) {
    if joined == Edges::default() {
        paint_squircle(bounds, radius, color, window);
    } else if !bounds.is_empty() {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            paint_squircle(panel_frame(bounds, radius, joined), radius, color, window);
        });
    }
}

// GPUI bins paths over their whole area. Limit that work to the corners
// when all cuts fall on device pixels. GPUI rounds rectangle clips outward
// and clips paths exactly, so fractional edges need the original path.
fn squircle_body(
    bounds: Bounds<Pixels>,
    radius: Pixels,
    clip: Bounds<Pixels>,
    scale: f32,
) -> Option<[Bounds<Pixels>; 3]> {
    let inner = bounds.inset(radius);
    let strips = [
        Bounds::from_corners(point(inner.left(), bounds.top()), inner.top_right()),
        Bounds::from_corners(
            point(bounds.left(), inner.top()),
            point(bounds.right(), inner.bottom()),
        ),
        Bounds::from_corners(inner.bottom_left(), point(inner.right(), bounds.bottom())),
    ];

    let aligned = |value: Pixels| value * scale == (value * scale).round();
    [bounds, inner, bounds.intersect(&clip)]
        .iter()
        .all(|rect| {
            [rect.left(), rect.right(), rect.top(), rect.bottom()]
                .into_iter()
                .all(aligned)
        })
        .then_some(strips)
}

type Corner = [(f32, f32); 17];

static CORNERS: LazyLock<[Corner; 4]> = LazyLock::new(|| {
    const EXPONENT: f32 = 2.75;
    let diagonal = 0.5_f32.powf(1. / EXPONENT);
    let arc: Corner = array::from_fn(|index| {
        let step = u8::try_from(index.min(16 - index)).expect("one of nine octant samples");
        let x = f32::from(step) / 8. * diagonal;
        let y = (1. - x.powf(EXPONENT)).powf(1. / EXPONENT);
        if index <= 8 { (x, y) } else { (y, x) }
    });

    [
        arc.map(|(x, y)| (x, -y)),
        arc.map(|(x, y)| (y, x)),
        arc.map(|(x, y)| (-x, y)),
        arc.map(|(x, y)| (-y, -x)),
    ]
});

fn panel_corners(
    bounds: Bounds<Pixels>,
    radius: Pixels,
    joined: Edges<bool>,
) -> [(Point<Pixels>, Pixels); 4] {
    let inner = bounds.inset(radius);
    let corner = |square, point, center| {
        if square {
            (point, px(0.))
        } else {
            (center, radius)
        }
    };

    [
        corner(
            joined.top || joined.right,
            bounds.top_right(),
            inner.top_right(),
        ),
        corner(
            joined.right || joined.bottom,
            bounds.bottom_right(),
            inner.bottom_right(),
        ),
        corner(
            joined.bottom || joined.left,
            bounds.bottom_left(),
            inner.bottom_left(),
        ),
        corner(joined.left || joined.top, bounds.origin, inner.origin),
    ]
}

fn append_corner(path: &mut PathBuilder, center: Point<Pixels>, radius: Pixels, arc: &Corner) {
    for &(x, y) in arc {
        path.line_to(center + point(radius * x, radius * y));
    }
}

fn paint_squircle(bounds: Bounds<Pixels>, radius: Pixels, color: Rgba, window: &mut Window) {
    if bounds.is_empty() {
        return;
    }

    let radius = radius
        .min(bounds.size.width / 2.)
        .min(bounds.size.height / 2.);
    let body = squircle_body(
        bounds,
        radius,
        window.content_mask().bounds,
        window.scale_factor(),
    );

    let mut path = PathBuilder::fill();
    if let Some(strips) = body {
        for rect in strips {
            if !rect.is_empty() {
                window.paint_quad(fill(rect, color));
            }
        }
    } else {
        path.move_to(point(bounds.left() + radius, bounds.top()));
    }

    let corners = panel_corners(bounds, radius, Edges::default());
    for ((center, r), arc) in corners.into_iter().zip(CORNERS.iter()) {
        if body.is_some() {
            path.move_to(center);
        }
        append_corner(&mut path, center, r, arc);
        if body.is_some() {
            paint_closed_path(path, color, window);
            path = PathBuilder::fill();
        }
    }

    if body.is_none() {
        paint_closed_path(path, color, window);
    }
}

fn paint_closed_path(mut path: PathBuilder, color: Rgba, window: &mut Window) {
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// The side of a pane that a colored band touches.
pub(crate) enum PaneEdge {
    /// A title or a hover header.
    Top,
    /// A status or error message.
    Bottom,
}

impl PaneEdge {
    /// Use the same path as the pane. Clip the opposite corners outside the band.
    #[must_use]
    pub(crate) fn background(self, color: u32, radius: f32, joined: Edges<bool>) -> AnyElement {
        if radius <= 0. {
            return div().absolute().inset_0().bg(rgb(color)).into_any_element();
        }

        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let radius = px(radius);
                let mut sides = joined;
                match self {
                    Self::Top => sides.bottom = true,
                    Self::Bottom => sides.top = true,
                }
                paint_panel(bounds, radius, rgb(color), sides, window);
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

/// Resolve sidebar colors for the current theme.
#[must_use]
pub fn sidebar_colors(ui: Ui) -> Ui {
    Ui {
        text: ui.sidebar_text.unwrap_or(ui.text),
        title: ui.sidebar_title.unwrap_or(ui.title),
        muted: ui.sidebar_muted.unwrap_or(ui.muted),
        ..ui
    }
}

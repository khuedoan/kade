use super::SIDEBAR_BUTTON_INSET;
use crate::components::buttons::toolbar_button;
use crate::components::chrome::metrics;
use crate::components::chrome::metrics::BUTTON;
use crate::theme::Ui;
use gpui::prelude::*;
use gpui::{
    App, ClickEvent, CursorStyle, Decorations, Div, FontWeight, MouseButton, Pixels, ResizeEdge,
    Window, WindowControls, div, px, rgb,
};
use kade_config::SidebarPosition;
use std::env;

// AppKit positions the first 14-point button by its top-left corner, not its center.
#[cfg(target_os = "macos")]
pub(super) const LIGHT_INSET: f32 = metrics::HEADER_CENTER - 7.;
const LIGHT_SPAN: f32 = 2. * 23.;
pub(crate) const AFTER_LIGHTS: f32 = metrics::BUTTON_INSET + LIGHT_SPAN + metrics::BUTTON_PITCH;

pub(super) const SELECTOR_MIN: f32 = 2. * BUTTON;
pub(super) const MIN_WIDTH: f32 = AFTER_LIGHTS
    + SELECTOR_MIN
    + metrics::BUTTON_GAP
    + BUTTON
    + metrics::STEP
    + BUTTON
    + metrics::BUTTON_INSET;

pub(super) fn minimum_size() -> gpui::Size<Pixels> {
    use crate::components::chrome::{COMPACT_TOOLBAR_HEIGHT, PANE_HEADER_HEIGHT, PANE_RAIL_HEIGHT};

    let body = 2. * PANE_HEADER_HEIGHT;
    gpui::size(
        px(MIN_WIDTH),
        px(COMPACT_TOOLBAR_HEIGHT + body + PANE_RAIL_HEIGHT),
    )
}

fn is_client(window: &Window) -> bool {
    cfg!(target_os = "linux") && matches!(window.window_decorations(), Decorations::Client { .. })
}

pub(crate) fn show_controls(window: &Window) -> bool {
    // Sway can select server decorations for a borderless tiled window.
    cfg!(target_os = "linux")
        && !window.is_fullscreen()
        && (is_client(window) || env::var_os("SWAYSOCK").is_some())
}

pub(crate) fn panel(
    window: &Window,
    ui: Ui,
    title: &'static str,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Option<Div> {
    show_controls(window).then(|| {
        div()
            .flex_none()
            .flex()
            .items_center()
            .bg(rgb(ui.chrome))
            .border_b_1()
            .border_color(rgb(ui.edge))
            .px_2()
            .child(
                div()
                    .flex_1()
                    .px_3()
                    .py_2()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title)
                    .on_mouse_down(MouseButton::Left, titlebar_press),
            )
            .child(toolbar_button(ui, "close-panel", "x", format!("Close {title}")).on_click(close))
    })
}

pub(crate) fn native_controls_width(window: &Window) -> f32 {
    if cfg!(target_os = "macos") && !window.is_fullscreen() {
        AFTER_LIGHTS
    } else {
        0.
    }
}

pub(crate) fn sidebar_button_inset(window: &Window, on_right: bool) -> f32 {
    if !cfg!(target_os = "macos") {
        return if show_controls(window) {
            SIDEBAR_BUTTON_INSET
        } else {
            metrics::BUTTON_INSET
        };
    }
    if on_right {
        return metrics::BUTTON_INSET;
    }

    native_controls_width(window).max(metrics::BUTTON_INSET)
}

pub(crate) fn titlebar_press(event: &gpui::MouseDownEvent, window: &mut Window, _: &mut App) {
    if event.click_count == 2 {
        window.titlebar_double_click();
    } else {
        window.start_window_move();
    }
}

#[cfg(target_os = "macos")]
pub(super) fn native_controls(
    window: &mut Window,
    cx: &mut App,
    auto_hide: bool,
    ui: Ui,
) -> Option<gpui::Stateful<Div>> {
    use std::cell::Cell;

    let last = window.use_state(cx, |_, _| Cell::new(None));
    let hover = auto_hide.then(|| window.use_state(cx, |_, _| false));
    let visible = hover.as_ref().is_none_or(|hover| *hover.read(cx));
    if last.read(cx).replace(Some(visible)) != Some(visible) {
        window.set_native_titlebar_visibility(visible);
    }

    hover.map(|hover| {
        div()
            .id("window-controls")
            .absolute()
            .top_0()
            .left_0()
            .w(px(native_controls_width(window)))
            .h(px(if visible {
                metrics::WINDOW_CONTROLS_HEIGHT
            } else {
                12.
            }))
            .on_hover(move |inside, _, cx| {
                hover.update(cx, |hover, cx| {
                    *hover = *inside;
                    cx.notify();
                });
            })
            .when(visible, |controls| {
                controls
                    .occlude()
                    .bg(rgb(ui.chrome))
                    .rounded_br_lg()
                    .on_mouse_down(MouseButton::Left, titlebar_press)
            })
    })
}

pub(super) fn controls(window: &Window) -> WindowControls {
    let mut controls = window.window_controls();
    controls.maximize &= window.is_resizable();
    controls.minimize &= window.is_minimizable();
    controls
}

pub(super) fn drag_area(window: &Window) -> Div {
    let controls = controls(window);
    div()
        .flex_1()
        .min_w(px(12.))
        .h_full()
        .on_mouse_down(MouseButton::Left, move |event, window, _| {
            if controls.maximize && event.click_count == 2 {
                window.zoom_window();
            } else {
                window.start_window_move();
            }
        })
        .when(controls.window_menu, |area| {
            area.on_mouse_down(MouseButton::Right, |event, window, _| {
                window.show_window_menu(event.position);
            })
        })
}

pub(super) fn buttons(
    ui: Ui,
    window: &Window,
    controls: WindowControls,
    sidebar: Option<SidebarPosition>,
) -> Div {
    use crate::components::chrome::Pressable as _;

    let (zoom_icon, zoom_label) = if window.is_maximized() {
        ("minimize-2", "Restore window")
    } else {
        ("maximize-2", "Maximize window")
    };

    let close = toolbar_button(ui, "close-window", "x", "Close window")
        .on_press(|_, window, _| window.remove_window());
    let minimize = controls.minimize.then(|| {
        toolbar_button(ui, "minimize-window", "minus", "Minimize window")
            .on_press(|_, window, _| window.minimize_window())
    });
    let maximize = controls.maximize.then(|| {
        toolbar_button(ui, "maximize-window", zoom_icon, zoom_label)
            .on_press(|_, window, _| window.zoom_window())
    });

    let row = div().flex().gap_1();
    if let Some(sidebar) = sidebar {
        row.when(sidebar == SidebarPosition::Right, |row| {
            row.flex_row_reverse()
        })
        .child(close)
        .child(div().w(px(BUTTON)))
        .children(minimize)
        .children(maximize)
    } else {
        row.pl_2()
            .children(minimize)
            .children(maximize)
            .child(close)
    }
}

pub(super) fn resize_handles(window: &Window) -> Option<Div> {
    if !is_client(window)
        || !window.is_resizable()
        || window.is_fullscreen()
        || window.is_maximized()
    {
        return None;
    }
    if matches!(window.window_decorations(), Decorations::Client { tiling } if tiling.is_tiled()) {
        return None;
    }

    let handles = resize_regions(px(5.), px(5.)).map(|(handle, edge)| {
        handle.on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.start_window_resize(edge);
        })
    });

    Some(div().absolute().inset_0().children(handles))
}

pub(crate) const fn resize_cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

pub(crate) fn resize_regions(
    border: Pixels,
    corner_size: Pixels,
) -> impl Iterator<Item = (Div, ResizeEdge)> {
    let horizontal = || div().left(corner_size).right(corner_size).h(border);
    let vertical = || div().top(corner_size).bottom(corner_size).w(border);
    let corner = || div().size(corner_size);

    [
        (horizontal().top_0(), ResizeEdge::Top),
        (horizontal().bottom_0(), ResizeEdge::Bottom),
        (vertical().left_0(), ResizeEdge::Left),
        (vertical().right_0(), ResizeEdge::Right),
        (corner().top_0().left_0(), ResizeEdge::TopLeft),
        (corner().top_0().right_0(), ResizeEdge::TopRight),
        (corner().bottom_0().left_0(), ResizeEdge::BottomLeft),
        (corner().bottom_0().right_0(), ResizeEdge::BottomRight),
    ]
    .into_iter()
    .map(|(region, edge)| {
        (
            region.absolute().occlude().cursor(resize_cursor(edge)),
            edge,
        )
    })
}

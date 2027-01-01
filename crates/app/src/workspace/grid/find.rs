use super::{Cell, Header};
use crate::actions::{FindStatus, Page, Palette};
use crate::components::chrome::metrics;
use crate::components::chrome::metrics::WINDOW_CONTROLS_HEIGHT;
use crate::components::{buttons, query_field};
use crate::layout;
use crate::theme::Ui;
use crate::window::Desktop;
use gpui::prelude::*;
use gpui::{Div, FontWeight, MouseButton, Role, Stateful, div, px, rgb};
use kade_terminal::FindDirection;

const FIND_INSET: f32 = 2. * metrics::STEP;
const MAX_WIDTH: f32 = 350.;

const MIN_INLINE: f32 = 180.;

pub(super) enum Bar {
    Inline(Div),
    Floating(Div),
}

#[derive(Clone, Copy)]
enum Controls {
    None,
    Window,
    FocusMode,
}

impl Header {
    fn inline_width(self, available: f32) -> Option<f32> {
        let threshold = 420.;
        let spare = available - threshold;
        (self == Self::Visible && spare >= 0.).then(|| (MIN_INLINE + spare / 2.).min(MAX_WIDTH))
    }

    fn find_y(self, top: f32, offset: f32, height: f32) -> f32 {
        let gap = metrics::BUTTON + FIND_INSET;
        let last = (height - gap).max(0.);

        if self != Self::Hidden && top + offset > last {
            (top - gap)
                .max(WINDOW_CONTROLS_HEIGHT + FIND_INSET)
                .min(last)
        } else {
            (top + offset).min(last)
        }
    }

    fn find_offset(self, bottom: f32, controls: Controls) -> f32 {
        let minimum = match controls {
            Controls::None if self == Self::Hidden => return FIND_INSET,
            Controls::None | Controls::Window => WINDOW_CONTROLS_HEIGHT,
            Controls::FocusMode => WINDOW_CONTROLS_HEIGHT + FIND_INSET,
        };

        match self {
            Self::Hidden => minimum,
            Self::Visible | Self::OnHover => minimum.max(bottom + FIND_INSET),
        }
    }
}

struct FloatingBounds {
    left: f32,
    width: f32,
}

fn floating_bounds(pane_width: f32, right: f32, grid_width: f32) -> FloatingBounds {
    let margins = 2. * FIND_INSET;
    let available = (grid_width - margins).max(1.);
    let width = (pane_width - margins).clamp(250., MAX_WIDTH).min(available);
    let left = (right - FIND_INSET - width).clamp(FIND_INSET, FIND_INSET + (available - width));
    FloatingBounds { left, width }
}

impl Cell {
    pub(super) fn prepare_find(&self, app: &Desktop, cx: &Context<Desktop>) -> Option<Bar> {
        let palette = app.overlay.palette.as_ref()?;
        let Page::FindText { pane, status } = &palette.page else {
            return None;
        };
        if *pane != self.id {
            return None;
        }

        let render = |width| {
            bar(
                app.settings.ui(),
                palette,
                status,
                app.input.keyboard.copy_mode.is_some(),
                width,
                cx,
            )
        };

        let available =
            self.width() - self.layout.controls.0.max(0.) - self.layout.controls.1.max(0.);
        if let Some(width) = self.layout.header.inline_width(available) {
            return Some(Bar::Inline(render(width)));
        }

        let (width, height) = app.grid.pane_viewport.size;
        let bounds = floating_bounds(
            self.width(),
            layout::logical_pixels(self.layout.rect.right),
            layout::logical_pixels(width),
        );

        let controls = if app.sidebar.focus_mode().is_some() {
            Controls::FocusMode
        } else if self.layout.under_controls {
            Controls::Window
        } else {
            Controls::None
        };
        let offset = self
            .layout
            .header
            .find_offset(self.border() + self.layout.title_layout.height, controls);
        let y = self.layout.header.find_y(
            layout::logical_pixels(self.layout.rect.top),
            offset,
            layout::logical_pixels(height),
        );

        Some(Bar::Floating(
            render(bounds.width)
                .absolute()
                .left(px(bounds.left))
                .top(px(y))
                .shadow_sm(),
        ))
    }
}

struct Notice {
    full: String,
    compact: String,
}

impl Notice {
    fn for_status(status: &FindStatus) -> Option<Self> {
        let message = match status {
            FindStatus::Idle => return None,
            FindStatus::LoadingHistory => Self {
                full: "Loading history…".into(),
                compact: "…".into(),
            },
            FindStatus::Searching => Self {
                full: "Searching…".into(),
                compact: "…".into(),
            },
            FindStatus::Matches(count) => Self {
                full: match count {
                    0 => "No matches".into(),
                    1 => "1 match".into(),
                    _ => format!("{count} matches"),
                },
                compact: count.to_string(),
            },
            FindStatus::Failed(error) => Self {
                full: error.clone(),
                compact: "!".into(),
            },
        };

        Some(message)
    }

    fn badge(self, width: f32, ui: Ui) -> Stateful<Div> {
        let label = self.full;
        let text = if width < 250. {
            self.compact
        } else {
            label.clone()
        };

        div()
            .id("find-status")
            .debug_selector(|| "find-status".into())
            .role(Role::Status)
            .aria_label(label.clone())
            .tooltip(buttons::tooltip(label.into(), ui))
            .max_w(px((width - 144.).max(0.).min(width * 0.4)))
            .min_w_0()
            .truncate()
            .text_xs()
            .text_color(rgb(ui.muted))
            .child(text)
    }
}

fn bar(
    ui: Ui,
    palette: &Palette,
    status: &FindStatus,
    copy_mode: bool,
    width: f32,
    cx: &Context<Desktop>,
) -> Div {
    use crate::components::chrome::Pressable as _;

    let compact = width < 280.;

    let step = |id, icon, label: &str, key, direction| {
        let label = if copy_mode {
            label.to_owned()
        } else {
            let hint = buttons::shortcut_label(key, cx.platform_info().os);
            format!("{label} · {hint}")
        };
        buttons::toolbar_button(ui, id, icon, label)
            .size(px(22.))
            .flex_shrink_0()
            .on_press(cx.listener(move |app, _, _, cx| {
                app.step_find(Some(direction), cx);
                cx.notify();
            }))
    };

    div()
        .w(px(width))
        .flex_shrink_0()
        .h(px(metrics::BUTTON))
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(2.))
        .px(px(4.))
        .rounded_lg()
        .bg(rgb(ui.chrome))
        .border_1()
        .border_color(rgb(ui.edge))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when(!compact, |bar| {
            bar.child(buttons::icon("search", 13., ui.muted))
        })
        .child(
            query_field::editor(
                "find-query",
                palette.page.placeholder(),
                if compact {
                    "Find…"
                } else {
                    palette.page.placeholder()
                },
                ui,
                palette,
                cx,
            )
            .px(px(4.))
            .text_size(px(13.))
            .font_weight(FontWeight::NORMAL),
        )
        .children(Notice::for_status(status).map(|message| message.badge(width, ui)))
        .child(step(
            "find-previous",
            "chevron-up",
            "Previous match",
            "Enter",
            FindDirection::Older,
        ))
        .child(step(
            "find-next",
            "chevron-down",
            "Next match",
            "Shift Enter",
            FindDirection::Newer,
        ))
        .child(
            buttons::toolbar_button(ui, "find-close", "x", "Close Find · Esc")
                .size(px(22.))
                .flex_shrink_0()
                .on_press(cx.listener(|app, _, _, cx| {
                    app.overlay
                        .dismiss_palette(&mut app.workspace, &mut app.input);
                    cx.notify();
                })),
        )
}

#[cfg(test)]
mod tests {
    use super::{
        Controls, FIND_INSET, Header, MAX_WIDTH, MIN_INLINE, WINDOW_CONTROLS_HEIGHT,
        floating_bounds,
    };

    #[test]
    fn compact_counts_keep_the_full_accessible_label() {
        use super::{FindStatus, Notice};

        for (count, expected) in [(0, "No matches"), (1, "1 match"), (237, "237 matches")] {
            let label = Notice::for_status(&FindStatus::Matches(count)).expect("a match count");
            assert_eq!(label.full, expected);
            assert_eq!(label.compact, count.to_string());
        }

        assert!(Notice::for_status(&FindStatus::Idle).is_none());
    }

    #[test]
    fn the_query_has_room_at_the_first_inline_pixel() {
        let threshold = 420.;
        assert_eq!(Header::Visible.inline_width(threshold - 1.), None);
        assert_eq!(Header::Visible.inline_width(threshold), Some(MIN_INLINE));
        assert_eq!(
            Header::Visible.inline_width(threshold + 1.),
            Some(MIN_INLINE + 0.5)
        );
        assert_eq!(Header::Visible.inline_width(900.), Some(MAX_WIDTH));

        for header in [Header::Hidden, Header::OnHover] {
            assert_eq!(header.inline_width(900.), None);
        }
    }

    #[test]
    fn floating_find_can_cross_the_pane_edge_but_stays_in_the_window() {
        for grid in [228., 340., 728.] {
            for right in [64., grid / 2., grid, grid + 64.] {
                let bounds = floating_bounds(64., right, grid);
                assert!(bounds.left >= FIND_INSET);
                assert!(bounds.left + bounds.width <= grid - FIND_INSET);
                assert_eq!(bounds.width, (grid - FIND_INSET - FIND_INSET).min(250.));
            }
        }
    }

    #[test]
    fn find_stays_below_both_rows_even_before_the_header_appears() {
        use crate::components::chrome::{PANE_HEADER_HEIGHT, metrics};

        let row = metrics::BORDER + PANE_HEADER_HEIGHT;
        let stacked = row + PANE_HEADER_HEIGHT;

        for header in [Header::Visible, Header::OnHover] {
            assert_eq!(
                header.find_offset(row, Controls::Window),
                WINDOW_CONTROLS_HEIGHT
            );
            assert_eq!(
                header.find_offset(stacked, Controls::Window),
                stacked + FIND_INSET
            );
            assert_eq!(
                header.find_offset(stacked, Controls::FocusMode),
                stacked + FIND_INSET
            );
        }

        assert_eq!(Header::Hidden.find_offset(row, Controls::None), FIND_INSET);
        assert_eq!(
            Header::Hidden.find_offset(row, Controls::Window),
            WINDOW_CONTROLS_HEIGHT
        );
        assert_eq!(
            Header::Hidden.find_offset(row, Controls::FocusMode),
            WINDOW_CONTROLS_HEIGHT + FIND_INSET
        );
    }

    #[test]
    fn find_moves_above_a_short_bottom_pane_instead_of_covering_its_menu() {
        use crate::components::chrome::metrics;

        for header in [Header::Visible, Header::OnHover] {
            for height in 168_u16..800 {
                let bottom = f32::from(height);
                let top = bottom - 50.;
                let y = header.find_y(top, WINDOW_CONTROLS_HEIGHT, bottom);
                assert_eq!(y + metrics::BUTTON + FIND_INSET, top);
                assert_eq!(
                    header.find_y(top - 60., WINDOW_CONTROLS_HEIGHT, bottom),
                    top - 60. + WINDOW_CONTROLS_HEIGHT
                );
            }
        }

        assert_eq!(Header::Hidden.find_y(486., FIND_INSET, 536.), 494.);
    }
}

use crate::components::Metrics;
use crate::{components, theme};
use gpui::{
    App, Bounds, ContentMask, Pixels, SharedString, TextRun, UnderlineStyle, Window, fill, point,
    px, rgb, size,
};
use kade_terminal::ViewportCursor;
use std::ops::Range;

/// Place the input method at the visible preedit caret. In password mode
/// return the terminal cell without painting any pending text.
#[must_use]
pub(crate) fn paint(
    ui: theme::Ui,
    cursor: Option<ViewportCursor>,
    preedit: Option<&(SharedString, Range<usize>)>,
    bounds: Bounds<Pixels>,
    metrics: &Metrics,
    window: &mut Window,
    cx: &mut App,
) -> Option<Bounds<Pixels>> {
    let cell = cursor?;
    let cursor = Bounds::new(
        bounds.origin
            + point(
                px(f32::from(cell.column) * metrics.cell_width),
                px(f32::from(cell.row) * metrics.line_height),
            ),
        size(px(metrics.cell_width), px(metrics.line_height)),
    );

    let Some((text, selection)) = preedit.filter(|_| !cell.password_input) else {
        return Some(cursor);
    };

    let run = TextRun {
        len: text.len(),
        font: metrics.font.clone(),
        color: rgb(ui.text).into(),
        background_color: None,
        underline: Some(UnderlineStyle {
            color: Some(rgb(ui.accent).into()),
            thickness: px(1.),
            wavy: false,
        }),
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.clone(), px(metrics.font_size), &[run], None);

    Some(
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let width = line.width.max(cursor.size.width);
            let x = cursor
                .origin
                .x
                .min(bounds.right() - width)
                .max(bounds.left());
            let origin = point(x, cursor.origin.y);
            let background = Bounds::new(origin, size(width, cursor.size.height));
            window.paint_quad(fill(background, rgb(ui.selection)));

            let left = line.x_for_index(selection.start);
            let right = line.x_for_index(selection.end);
            let range = Bounds::new(
                point(origin.x + left.min(right), origin.y),
                size((right - left).abs().max(px(1.)), cursor.size.height),
            );
            window.paint_quad(fill(range, rgb(ui.accent).opacity(0.35)));
            components::paint_line(&line, origin, cursor.size.height, window, cx);

            let x = (origin.x + right).clamp(bounds.left(), bounds.right());
            Bounds::new(point(x, origin.y), cursor.size)
        }),
    )
}

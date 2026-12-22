use crate::components::{chrome, graphics};
use gpui::prelude::*;
use gpui::{
    Div, FontStyle, FontWeight, HighlightStyle, ObjectFit, Pixels, RenderImage, Role, ScrollHandle,
    SharedString, Stateful, StyledText, canvas, div, point, px, relative, rgb,
};
use kade_config::theme::Ui;
use kade_preview::text::{Document, Kind, Line, Style};
use std::slice;
use std::sync::Arc;

/// Content of the current file view, including progress and failure states.
#[derive(Clone)]
pub(crate) enum FilePreview {
    /// The file has no displayable content yet.
    Loading,
    /// Percentage of the remote file received.
    Downloading(u8),
    /// Plain text displayed without document styling.
    Text(SharedString),
    /// A parsed document with structured blocks and styled text.
    Document(Arc<Document>),
    /// A still image, animation or rendered page.
    Image {
        /// Decoded image shared with the renderer.
        image: Arc<RenderImage>,
        /// Zero-based frame to display.
        frame: usize,
    },
    /// Reason the file cannot be displayed.
    Unavailable(SharedString),
}

impl FilePreview {
    /// Build the preview with its file name, pane controls, scroll position and optional
    /// footer.
    #[must_use]
    pub(crate) fn render(
        self,
        ui: Ui,
        path: &str,
        navigation: Option<Div>,
        actions: Div,
        scroll: &ScrollHandle,
        footer: Option<Div>,
    ) -> Stateful<Div> {
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        let title = chrome::pane_title(ui, name.clone(), None, None)
            .id("file-preview-name")
            .role(Role::Label)
            .aria_label(name.clone())
            .px(px(4.));

        let heading = div()
            .flex()
            .h_full()
            .min_w_0()
            .items_center()
            .children(navigation)
            .child(title);

        let header = chrome::pane_header(ui, heading, true, None, 10., None)
            .h(px(44.))
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .border_b_1()
            .border_color(rgb(ui.edge))
            .child(actions);

        chrome::dialog(ui, ui.canvas)
            .id("file-preview")
            .role(Role::Dialog)
            .aria_label("File preview")
            .w_full()
            .max_w(px(840.))
            .h(relative(0.86))
            .max_h(px(860.))
            .flex()
            .flex_col()
            .child(header)
            .child(self.body(ui, &name, scroll))
            .children(footer)
    }

    /// Display the same content and scroll position inside a dialog or a regular pane.
    #[must_use]
    pub(crate) fn body(self, ui: Ui, name: &str, scroll: &ScrollHandle) -> Stateful<Div> {
        let body = div()
            .id("file-preview-content")
            .flex_1()
            .min_h_0()
            .mx(px(20.))
            .my(px(16.))
            .text_size(px(14.))
            .line_height(px(22.))
            .text_color(rgb(ui.text));

        let text_body = |body: Stateful<Div>, text: SharedString, muted| {
            body.overflow_y_scroll().track_scroll(scroll).child(
                div()
                    .id("file-preview-text")
                    .role(Role::Label)
                    .aria_label(text.clone())
                    .when(muted, |label| label.text_color(rgb(ui.muted)))
                    .when(!muted, |label| label.font_family("Fira Mono"))
                    .child(text),
            )
        };

        match self {
            Self::Image { image, frame } => body.m(px(12.)).flex().flex_col().items_center().child(
                div()
                    .id("file-preview-image")
                    .role(Role::Image)
                    .aria_label(name.to_owned())
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, (), window, _| {
                                let fit = ObjectFit::Contain.get_bounds(bounds, image.size(frame));
                                graphics::paint_image(window, bounds, fit, image, frame);
                            },
                        )
                        .absolute()
                        .inset_0(),
                    ),
            ),

            Self::Document(document) => body
                .overflow_scroll()
                .flex()
                .flex_col()
                .items_start()
                .track_scroll(scroll)
                .children(blocks(ui, &document)),

            Self::Downloading(percent) => {
                text_body(body, format!("Downloading… {percent}%").into(), true)
            }
            Self::Loading => text_body(body, "Loading preview…".into(), true),
            Self::Text(text) if text.is_empty() => text_body(body, "Empty file".into(), true),
            Self::Text(text) => text_body(body, text, false),
            Self::Unavailable(reason) => text_body(body, reason, true),
        }
    }
}

/// Move horizontally by three quarters of a viewport per step. Positive steps reveal the right
/// side.
pub(crate) fn pan(scroll: &ScrollHandle, direction: f32) {
    let offset = scroll.offset();
    let step = scroll.bounds().size.width * 0.75;
    let x = (offset.x - step * direction).clamp(-scroll.max_offset().x, px(0.));
    scroll.set_offset(point(x, offset.y));
}

/// Scroll by signed text lines. Positive values move down.
pub(crate) fn scroll_lines(scroll: &ScrollHandle, lines: f32) {
    scroll_vertical(scroll, px(20.) * lines);
}

/// Scroll by signed viewport heights. Positive values move down.
pub(crate) fn scroll_pages(scroll: &ScrollHandle, pages: f32) {
    scroll_vertical(scroll, scroll.bounds().size.height * pages);
}

fn scroll_vertical(scroll: &ScrollHandle, step: Pixels) {
    let offset = scroll.offset();
    let y = (offset.y - step).clamp(-scroll.max_offset().y, px(0.));
    scroll.set_offset(point(offset.x, y));
}

/// Display one file transfer with a cancel button.
#[must_use]
pub(crate) fn transfer_notice(
    ui: Ui,
    width: f32,
    top: f32,
    name: String,
    label: String,
    percent: u8,
    cancel: Stateful<Div>,
) -> Div {
    chrome::dialog(ui, ui.surface)
        .absolute()
        .occlude()
        .top(px(top + 12.))
        .right(px(12.))
        .w(px((width - 24.).clamp(0., 320.)))
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap_1()
        .text_sm()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("transfer-file")
                        .role(Role::Label)
                        .aria_label(format!("{label} {name} · {percent}%"))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(name),
                )
                .child(cancel),
        )
        .child(
            div()
                .flex()
                .justify_between()
                .text_xs()
                .text_color(rgb(ui.muted))
                .child(label)
                .child(format!("{percent}%")),
        )
        .child(
            div()
                .w_full()
                .h(px(4.))
                .rounded_full()
                .bg(rgb(ui.canvas))
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .bg(rgb(ui.accent))
                        .w(relative(f32::from(percent) / 100.)),
                ),
        )
}

fn highlight(ui: Ui, style: Style) -> HighlightStyle {
    let mut mark = HighlightStyle::default();
    let color = match style {
        Style::Strong => {
            mark.font_weight = Some(FontWeight::BOLD);
            ui.title
        }
        Style::Emphasis => {
            mark.font_style = Some(FontStyle::Italic);
            ui.text
        }
        Style::InlineCode => {
            mark.background_color = Some(rgb(ui.chrome).into());
            ui.warning
        }
        Style::Link | Style::Function => ui.accent,
        Style::Comment => ui.muted,
        Style::String => ui.success,
        Style::Keyword => ui.error,
        Style::Number | Style::Type => ui.warning,
        Style::Plain => ui.text,
    };

    mark.color = Some(rgb(color).into());
    mark
}

fn styled(ui: Ui, lines: &[Line]) -> StyledText {
    let mut text = String::new();
    let mut marks = Vec::new();

    for (index, line) in lines.iter().enumerate() {
        if index != 0 {
            text.push('\n');
        }

        for span in &line.spans {
            let start = text.len();
            text.push_str(&span.text);
            if span.style != Style::Plain {
                marks.push((start..text.len(), highlight(ui, span.style)));
            }
        }
    }

    StyledText::new(text).with_highlights(marks)
}

fn block(ui: Ui, lines: &[Line], standalone: bool) -> Div {
    let row = div()
        .flex_shrink_0()
        .when(standalone, Styled::whitespace_nowrap)
        .when(!standalone, Styled::w_full)
        .text_color(rgb(ui.text));

    let row = match lines[0].kind {
        Kind::Heading(level) => row
            .mt(px(if level == 1 { 2. } else { 14. }))
            .mb_2()
            .line_height(px(if level == 1 { 32. } else { 26. }))
            .text_color(rgb(ui.title))
            .font_weight(FontWeight::BOLD)
            .text_size(px(match level {
                1 => 24.,
                2 => 20.,
                _ => 17.,
            })),
        Kind::Code => row
            .when(!standalone, |row| {
                row.bg(rgb(ui.chrome)).rounded_md().p_3().my_2()
            })
            .font_family("Fira Mono")
            .line_height(px(20.)),
        Kind::Quote => row
            .border_l_2()
            .border_color(rgb(ui.accent))
            .pl_3()
            .my_1()
            .text_color(rgb(ui.muted)),
        Kind::Rule => return row.my_2().h(px(1.)).bg(rgb(ui.edge)),
        Kind::Body => row.mb_2(),
        Kind::Item => row.my_1(),
        Kind::Cell { header, .. } => {
            return row
                .min_w(px(128.) * lines.len())
                .flex()
                .gap_4()
                .py_1()
                .border_b_1()
                .border_color(rgb(ui.edge))
                .when(header, |r| {
                    r.font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(ui.title))
                })
                .children(lines.iter().map(|cell| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(styled(ui, slice::from_ref(cell)))
                }));
        }
    };

    row.child(styled(ui, lines))
}

fn blocks(ui: Ui, document: &Document) -> impl Iterator<Item = Div> + '_ {
    let groups = document.lines.chunk_by(|a, b| {
        matches!(b.kind, Kind::Cell { first: false, .. })
            || a.kind == b.kind && matches!(a.kind, Kind::Code | Kind::Item | Kind::Quote)
    });
    let source = document.lines.iter().all(|line| line.kind == Kind::Code);

    groups.map(move |lines| block(ui, lines, source))
}

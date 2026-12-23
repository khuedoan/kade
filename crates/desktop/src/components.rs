//! GPUI components for terminal panes and workspace controls.

pub(crate) mod buttons;
mod choices;
pub(crate) mod feedback;
mod indicators;
pub(crate) mod query_field;

/// Shared header, toolbar, sidebar and pane controls.
pub(crate) mod chrome;
/// Terminal font selection and measurement.
pub(crate) mod font;
mod graphics;
mod icons;
/// Text composition and caret placement for input methods.
pub(crate) mod ime;
mod modal;
/// Pane geometry, divider placement and directional focus.
pub(crate) mod navigation;
mod paint;
/// Display file contents and transfer progress.
pub(crate) mod preview;

pub(crate) use self::font::Metrics;
pub use self::graphics::Screen;
pub use self::icons::Icons;
pub(crate) use self::modal::ModalBackground;
pub(crate) use self::paint::{
    Cursor, CursorDecoration, PaneBackground, PaneCursor, PaneStyle, TextLayers, Viewport, paint,
    paint_line,
};

/// Embedded terminal font, also used to render file previews.
pub(crate) const FIRA_MONO: &[u8] = include_bytes!("../assets/FiraMono-Medium.ttf");
/// Fallback face for symbols absent from the terminal font.
pub(crate) const FIRA_CODE_NERD_MONO: &[u8] =
    include_bytes!("../assets/FiraCodeNerdFontMono-Regular.ttf");

/// Default sidebar width in logical pixels.
pub const WORKSPACE_SIDEBAR_WIDTH: i32 = 240;

/// Encode a private invitation as square rows of dark and light QR modules.
///
/// # Errors
/// Fails if the invitation cannot fit in a QR code.
pub fn invitation_qr(invitation: &str) -> anyhow::Result<Vec<Vec<bool>>> {
    let code = qrcode::QrCode::new(invitation)?;
    Ok(code
        .to_colors()
        .chunks(code.width())
        .map(|row| {
            row.iter()
                .map(|color| *color == qrcode::Color::Dark)
                .collect()
        })
        .collect())
}

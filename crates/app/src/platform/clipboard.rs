use crate::workspace::View;
use gpui::{App, ClipboardItem};

impl View {
    pub(crate) fn read_clipboard(&self, cx: &App) -> Option<ClipboardItem> {
        match self {
            Self::Window | Self::OpeningTab(_) => cx.read_from_clipboard(),
            #[cfg(feature = "scene")]
            Self::Scene(scene) => scene.read_clipboard(),
        }
    }

    pub(crate) fn write_clipboard(&self, text: String, cx: &App) {
        match self {
            Self::Window | Self::OpeningTab(_) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            #[cfg(feature = "scene")]
            Self::Scene(scene) => scene.write_clipboard(text),
        }
    }
}

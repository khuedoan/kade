mod animation;
mod content;
mod controls;
mod download;
mod drag;
#[cfg(target_os = "macos")]
mod finder;
#[cfg(target_os = "macos")]
mod pasteboard;
mod pdf;
mod picker;
mod targets;
mod upload;
mod view;

pub(crate) use self::controls::Action as FileAction;
pub(crate) use self::drag::FileDrag;
pub(crate) use self::upload::{ActiveTransfer, Upload};
pub(crate) use self::view::FileView;
use crate::window::input::InputState;
use crate::workspace::WorkspaceView;
pub(crate) use crate::workspace::file_panes::{FilePane, Target};
use async_channel::Sender;
use kade_preview::navigation::Selection;
use std::sync::Arc;

/// The open file preview and the paths visited in this window.
#[derive(Default)]
pub(crate) struct Previews {
    pub(crate) preview: Option<Selection<FileView>>,
    pub(crate) recent_paths: Vec<String>,
}

pub(crate) enum PreviewRequest {
    Pick,
    Point(gpui::Point<gpui::Pixels>),
    Path(Arc<str>),
    QuickPath(Arc<str>),
}

fn percent(done: u64, total: u64) -> u8 {
    if done >= total {
        return 100;
    }

    u8::try_from(100 * u128::from(done) / u128::from(total))
        .expect("a partial transfer is below 100 percent")
}

fn report_changes<T: Copy + Eq>(progress: &Sender<T>) -> impl FnMut(T) + '_ {
    let mut last = None;
    move |value| {
        if last != Some(value) && progress.force_send(value).is_ok() {
            last = Some(value);
        }
    }
}

impl Previews {
    pub(crate) const fn file_dialog_open(&self, input: &InputState) -> bool {
        self.preview.is_some() || input.keyboard.pending_insert.is_some()
    }
}

impl WorkspaceView {
    pub(crate) fn can_insert_file(&self, input: &InputState) -> bool {
        input.keyboard.pending_paste.is_none()
            && self.file_pane().is_some_and(|id| self.live_input(id))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn progress_is_bounded_even_for_empty_or_large_transfers() {
        assert_eq!(super::percent(0, 0), 100);
        assert_eq!(super::percent(0, 10), 0);
        assert_eq!(super::percent(1, 3), 33);

        assert_eq!(super::percent(u64::MAX - 1, u64::MAX), 99);
        assert_eq!(super::percent(u64::MAX, u64::MAX), 100);
    }
}

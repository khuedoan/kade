//! A file selection owns one document. Only that document can receive its replies.

#[cfg(all(test, feature = "visual-tests"))]
mod tests;

use super::content::{self, PreviewFile};
use super::pdf::{PageChange, Pdf};
mod refresh;
use crate::components::preview;
use crate::components::preview::FilePreview;
use crate::connection::Host;
use crate::window;
use crate::window::Desktop;
use crate::workspace::grid::Frame;
use async_channel::Sender;
use gpui::{
    App, AppContext as _, Context, Entity, EntityId, Keystroke, ScrollHandle, Subscription, Task,
};
use kade_preview::navigation::Step;
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) struct FileView {
    document: Entity<Document>,
    _updates: Subscription,
}

pub(super) struct Document {
    _reads: Task<()>,
    page: Option<Task<()>>,
    content: FilePreview,
    scroll: ScrollHandle,
    file: Option<PreviewFile>,
    viewer: Viewer,
}

enum Viewer {
    New,
    Preparing { _copy: Task<()> },
    Ready(PathBuf),
    Failed(String),
}

impl FileView {
    pub(crate) fn load(host: Host, path: Arc<str>, cx: &mut Context<Desktop>) -> Self {
        let document = cx.new(|cx| Document::live(host, path, cx));
        Self::observe(document, cx)
    }

    fn observe(document: Entity<Document>, cx: &mut Context<Desktop>) -> Self {
        let updates = cx.observe(&document, |_, _, cx| cx.notify());
        Self {
            document,
            _updates: updates,
        }
    }

    #[cfg(test)]
    #[cfg(all(feature = "visual-tests", debug_assertions))]
    pub(crate) fn sample(path: &str, bytes: &[u8], cx: &mut Context<Desktop>) -> Self {
        let bytes = bytes.to_vec();
        let document = cx.new(|cx| Document::load(path.into(), move |_, _| Ok(bytes), cx));
        Self::observe(document, cx)
    }

    #[cfg(test)]
    #[cfg(all(feature = "visual-tests", debug_assertions))]
    pub(crate) fn scroll_offset(&self, cx: &App) -> gpui::Pixels {
        self.read(cx).scroll.offset().y
    }

    pub(crate) fn snapshot(&self, cx: &App) -> FilePreview {
        self.read(cx).content.clone()
    }

    pub(super) fn id(&self) -> EntityId {
        self.document.entity_id()
    }

    pub(super) fn read<'a>(&self, cx: &'a App) -> &'a Document {
        self.document.read(cx)
    }

    pub(super) fn open(&self, cx: &mut App) {
        self.document.update(cx, Document::open);
    }

    pub(super) fn turn(&self, step: Step, cx: &mut App) {
        self.document
            .update(cx, |view, cx| view.show_page(PageChange::By(step), cx));
    }

    pub(super) fn key(&self, key: &Keystroke, cx: &mut App) {
        self.document.update(cx, |view, cx| view.key(key, cx));
    }
}

impl Document {
    #[cfg(all(test, feature = "visual-tests"))]
    fn load(
        path: Arc<str>,
        read: impl FnOnce(&str, &Sender<u8>) -> anyhow::Result<Vec<u8>> + Send + 'static,
        cx: &Context<Self>,
    ) -> Self {
        Self::new(Self::read_file(path, read, None, cx))
    }

    fn read_file(
        path: Arc<str>,
        read: impl FnOnce(&str, &Sender<u8>) -> anyhow::Result<Vec<u8>> + Send + 'static,
        pending: Option<async_channel::Receiver<()>>,
        cx: &Context<Self>,
    ) -> Task<()> {
        window::with_progress(
            cx,
            move |progress| {
                PreviewFile::load(&path, || progress.is_closed(), |path| read(path, progress))
            },
            |view, percent| {
                if view.file.is_none() {
                    view.content = FilePreview::Downloading(percent);
                }
            },
            move |view, result, cx| {
                if pending.is_none_or(|queue| queue.is_empty()) {
                    view.loaded(result, cx);
                }
            },
        )
    }

    fn new(reads: Task<()>) -> Self {
        Self {
            _reads: reads,
            page: None,
            content: FilePreview::Loading,
            scroll: ScrollHandle::new(),
            file: None,
            viewer: Viewer::New,
        }
    }

    fn loaded(
        &mut self,
        result: Option<anyhow::Result<(PreviewFile, FilePreview)>>,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = result else { return };

        self.page = None;
        self.viewer = Viewer::New;
        let previous = self.pdf().map(Pdf::page);
        self.file = None;
        self.content = match result {
            Ok((file, content)) => {
                self.file = Some(file);
                content
            }
            Err(error) => FilePreview::Unavailable(error.to_string().into()),
        };
        if let Some(previous) = previous
            && let Some(pdf) = self.file.as_mut().and_then(|file| file.pdf.as_mut())
            && pdf.restore_page(previous)
        {
            self.render_pdf(cx);
        }
        cx.notify();
    }

    pub(super) fn present(&self, frame: &mut Frame) -> FilePreview {
        self.file
            .as_ref()
            .and_then(|file| file.animation.as_ref())
            .map_or_else(
                || self.content.clone(),
                |animation| animation.present(frame),
            )
    }

    pub(super) const fn scroll(&self) -> &ScrollHandle {
        &self.scroll
    }

    pub(super) fn bytes(&self) -> Option<&Arc<Vec<u8>>> {
        Some(&self.file.as_ref()?.bytes)
    }

    pub(super) fn pdf(&self) -> Option<&Pdf> {
        self.file.as_ref()?.pdf.as_ref()
    }

    pub(super) const fn can_open(&self) -> bool {
        self.file.is_some() && !matches!(self.viewer, Viewer::Preparing { .. })
    }

    pub(super) fn viewer_error(&self) -> Option<&str> {
        match &self.viewer {
            Viewer::Failed(message) => Some(message),
            Viewer::New | Viewer::Preparing { .. } | Viewer::Ready(_) => None,
        }
    }

    fn key(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        match key.key.as_str() {
            "left" if key.modifiers.shift => preview::pan(&self.scroll, -1.),
            "right" if key.modifiers.shift => preview::pan(&self.scroll, 1.),

            "up" | "pageup" if self.pdf().is_some() => {
                return self.show_page(PageChange::By(Step::Previous), cx);
            }
            "down" | "pagedown" if self.pdf().is_some() => {
                return self.show_page(PageChange::By(Step::Next), cx);
            }
            "home" => return self.show_page(PageChange::First, cx),
            "end" => return self.show_page(PageChange::Last, cx),

            "up" => preview::scroll_lines(&self.scroll, -1.),
            "down" => preview::scroll_lines(&self.scroll, 1.),
            "pageup" => preview::scroll_pages(&self.scroll, -1.),
            "pagedown" => preview::scroll_pages(&self.scroll, 1.),
            _ => return,
        }
        cx.notify();
    }

    fn show_page(&mut self, change: PageChange, cx: &mut Context<Self>) {
        let Some(pdf) = self.file.as_mut().and_then(|file| file.pdf.as_mut()) else {
            return;
        };

        if !pdf.turn(change) {
            return;
        }

        if !matches!(self.content, FilePreview::Loading) {
            self.render_pdf(cx);
        }
        cx.notify();
    }

    fn render_pdf(&mut self, cx: &Context<Self>) {
        let Some(pdf) = self.pdf().cloned() else {
            return;
        };

        let page = pdf.page();
        self.content = FilePreview::Loading;
        let render = cx.background_spawn(async move { pdf.render() });
        self.page = Some(cx.spawn(async move |view, cx| {
            let result = render.await;
            window::update_if_alive(&view, cx, |view, cx| {
                if view.pdf().is_some_and(|pdf| pdf.page() != page) {
                    return view.render_pdf(cx);
                }

                view.content = match result {
                    Ok(image) => FilePreview::Image { image, frame: 0 },
                    Err(error) => FilePreview::Unavailable(format!("Page {page}. {error}").into()),
                };
                cx.notify();
            });
        }));
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        match &self.viewer {
            Viewer::Ready(path) => return cx.open_with_system(path),
            Viewer::Preparing { .. } => return,
            Viewer::New | Viewer::Failed(_) => {}
        }
        let Some(file) = self.file.clone() else {
            return;
        };

        let copy = cx.background_spawn(async move { file.viewer_copy() });
        let task = cx.spawn(async move |view, cx| {
            let result = copy.await;
            window::update_if_alive(&view, cx, |view, cx| {
                view.viewer = match result {
                    Ok(copy) => {
                        let path = copy.to_path_buf();
                        cx.open_with_system(&copy);
                        content::keep_until_quit(copy, cx);
                        Viewer::Ready(path)
                    }
                    Err(error) => Viewer::Failed(format!("Cannot prepare a local copy. {error}")),
                };
                cx.notify();
            });
        });
        self.viewer = Viewer::Preparing { _copy: task };
        cx.notify();
    }
}

use super::animation::Animation;
use super::pdf::Pdf;
use crate::components;
use crate::components::preview::FilePreview;
use anyhow::Result;
use kade_preview::Content;
use std::sync::Arc;

pub(super) fn render_frame(mut frame: image::Frame) -> image::Frame {
    for pixel in frame.buffer_mut().pixels_mut() {
        pixel.0.swap(0, 2);
    }

    frame
}

pub(super) fn render_image(pixels: image::RgbaImage) -> Arc<gpui::RenderImage> {
    Arc::new(gpui::RenderImage::new([render_frame(image::Frame::new(
        pixels,
    ))]))
}

#[derive(Clone)]
pub(super) struct PreviewFile {
    pub(super) bytes: Arc<Vec<u8>>,
    suffix: &'static str,
    pub(super) pdf: Option<Pdf>,
    pub(super) animation: Option<Animation>,
}

impl PreviewFile {
    fn decode(name: &str, bytes: Vec<u8>) -> Result<(Self, FilePreview)> {
        let preview = kade_preview::decode(name, &bytes, components::FIRA_MONO)?;
        let mut file = Self {
            bytes: Arc::new(bytes),
            suffix: preview.suffix,
            pdf: None,
            animation: None,
        };

        let content = match preview.content {
            Content::Text(text) => FilePreview::Text(text.into()),
            Content::Document(doc) => FilePreview::Document(Arc::new(doc)),
            Content::Image(image) => FilePreview::Image {
                image: render_image(image),
                frame: 0,
            },
            Content::Animation(decoded) => {
                let playback = Animation::new(decoded);
                let first = playback.frame(0);
                file.animation = Some(playback);
                first
            }
            Content::Unavailable(reason) => FilePreview::Unavailable(reason.to_string().into()),
            Content::Pdf => {
                let first = Pdf::load(&file.bytes).and_then(|pdf| {
                    let image = pdf.render();
                    file.pdf = Some(pdf);
                    image
                });

                match first {
                    Ok(image) => FilePreview::Image { image, frame: 0 },
                    Err(error) => FilePreview::Unavailable(error.to_string().into()),
                }
            }
        };

        Ok((file, content))
    }

    pub(super) fn load(
        name: &str,
        canceled: impl Fn() -> bool,
        read: impl FnOnce(&str) -> Result<Vec<u8>>,
    ) -> Option<Result<(Self, FilePreview)>> {
        if canceled() {
            return None;
        }

        let bytes = read(name);
        (!canceled()).then(|| bytes.and_then(|bytes| Self::decode(name, bytes)))
    }

    pub(super) fn viewer_copy(&self) -> Result<tempfile::TempPath> {
        temporary_copy("kade-preview-", self.suffix, &self.bytes)
    }
}

pub(super) fn temporary_copy(
    prefix: &str,
    suffix: &str,
    bytes: &[u8],
) -> Result<tempfile::TempPath> {
    use std::io::Write as _;

    let mut file = tempfile::Builder::new()
        .prefix(prefix)
        .suffix(suffix)
        .tempfile()?;
    file.write_all(bytes)?;
    Ok(file.into_temp_path())
}

pub(super) fn keep_until_quit<T: 'static>(copy: T, cx: &gpui::App) {
    let mut copy = Some(copy);
    cx.on_app_quit(move |_| {
        drop(copy.take());
        async {}
    })
    .detach();
}

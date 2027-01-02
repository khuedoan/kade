use super::animation::Animation;
use super::pdf::Pdf;
use crate::components;
use crate::components::preview::FilePreview;
use anyhow::Result;
use kade_preview::Content;
use std::sync::Arc;

pub(super) fn render_frame(mut frame: image::Frame) -> gpui::ImageFrame {
    for pixel in frame.buffer_mut().pixels_mut() {
        pixel.0.swap(0, 2);
    }

    let delay = frame.delay().into();
    let buffer = frame.into_buffer();
    gpui::ImageFrame::from_bgra(buffer.width(), buffer.height(), buffer.into_raw(), delay)
        .expect("decoded image has complete pixels")
}

pub(super) fn render_image(pixels: image::RgbaImage) -> Arc<gpui::RenderImage> {
    Arc::new(gpui::RenderImage::from_frames([render_frame(
        image::Frame::new(pixels),
    )]))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Cursor;

    #[test]
    fn closing_a_preview_skips_queued_reads_and_discards_delayed_results() {
        let path = "/tmp/report";
        let (progress, updates) = async_channel::bounded::<usize>(1);
        let canceled = || progress.is_closed();

        let delayed = PreviewFile::load(path, canceled, |source| {
            assert_eq!(source, "/tmp/report");
            drop(updates);
            Ok(b"old contents".to_vec())
        });

        assert!(delayed.is_none());
        assert!(PreviewFile::load(path, canceled, |_| panic!("unexpected file read")).is_none());
    }

    #[test]
    fn oversized_images_can_still_open_in_the_system_viewer() -> Result<()> {
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(4097, 1).write_to(&mut bytes, image::ImageFormat::Png)?;

        let (file, preview) = PreviewFile::decode("unknown", bytes.get_ref().clone())?;
        assert!(matches!(preview, FilePreview::Unavailable(_)));

        let copy = file.viewer_copy()?;
        assert_eq!(copy.extension().unwrap(), "png");
        assert_eq!(fs::read(copy)?, bytes.into_inner());

        Ok(())
    }

    #[test]
    fn an_unrenderable_pdf_is_available_to_the_system_viewer() -> Result<()> {
        let bytes = b"%PDF-1.7\ninvalid";
        let (file, preview) = PreviewFile::decode("unknown", bytes.to_vec())?;
        assert!(matches!(preview, FilePreview::Unavailable(_)));

        let copy = file.viewer_copy()?;
        assert_eq!(copy.extension().unwrap(), "pdf");
        assert_eq!(fs::read(copy)?, bytes);

        Ok(())
    }

    #[test]
    fn system_viewer_gets_a_private_copy_with_a_content_based_extension() -> Result<()> {
        let source = b"#!/bin/sh\necho hello\n";
        let (file, _) = PreviewFile::decode("unknown", source.to_vec())?;
        let copy = file.viewer_copy()?;
        assert_eq!(copy.extension().unwrap(), "txt");
        assert_eq!(fs::read(&copy)?, source);

        {
            use std::os::unix::fs::PermissionsExt as _;

            assert_eq!(fs::metadata(&copy)?.permissions().mode() & 0o177, 0);
        }

        let path = copy.to_path_buf();
        drop(copy);
        assert!(!path.exists());

        let (file, content) = PreviewFile::decode("unknown", b"\x89PNG\r\n\x1a\n".to_vec())?;
        assert!(matches!(content, FilePreview::Unavailable(_)));
        assert_eq!(file.suffix, ".png");

        let (file, preview) = PreviewFile::decode("unknown.desktop", b"\0binary".to_vec())?;
        assert!(matches!(preview, FilePreview::Unavailable(_)));
        let copy = file.viewer_copy()?;
        assert_eq!(copy.extension().unwrap(), "bin");
        assert_eq!(fs::read(copy)?, b"\0binary");

        Ok(())
    }
}

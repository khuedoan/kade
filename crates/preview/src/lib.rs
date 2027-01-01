//! Prepare terminal file previews without opening paths or starting external viewers.

mod animation;
mod bitmap;
pub mod navigation;
mod svg;
pub mod text;

pub use animation::Animation;
pub use bitmap::raster;
use image::error::LimitError;
use image::{ImageError, ImageFormat, RgbaImage};
use kade_protocol::filesystem::MAX_MEDIA_PREVIEW_BYTES;
use std::path::Path;
use std::str::Utf8Error;
use thiserror::Error;

const MAX_PREVIEW_BYTES: usize = 256 * 1024;
const MAX_SVG_BYTES: usize = 256 * 1024;

/// Why a file cannot be previewed at the requested size or in the detected format.
#[derive(Debug, Error)]
pub enum PreviewError {
    /// The input exceeds the byte budget for this format.
    #[error("The file is too large to preview")]
    TooLarge,
    /// The data is neither a supported media format nor UTF-8.
    #[error("Cannot preview this file. Open it in the system viewer or save a copy.")]
    Binary(#[from] Utf8Error),
    /// The text contains control characters.
    #[error("Preview is available for plain text files")]
    Controls,
    /// The image exceeds the pixel or allocation budget.
    #[error("Image exceeds the preview limits. Open it in the system viewer.")]
    ImageLimit(#[source] LimitError),
    /// A recognized image format could not be decoded.
    #[error("Cannot decode this image. Open it in the system viewer or save a copy.")]
    Image(#[source] ImageError),
}

/// The representation selected from the file contents and the display limits.
pub enum Content {
    /// Plain UTF-8 without formatting.
    Text(String),
    /// Styled lines, source code or table cells.
    Document(text::Document),
    /// One rasterized frame with RGBA pixels.
    Image(RgbaImage),
    /// Composed frames with their original delays and repeat count.
    Animation(Animation),
    /// The original bytes need a separate page renderer.
    Pdf,
    /// A message to display when the file cannot be rendered inline.
    Unavailable(PreviewError),
}

/// Display data and a file suffix for the same input bytes.
pub struct Preview {
    /// What to show while the user decides whether to open or save the file.
    pub content: Content,
    /// Suffix for a temporary viewer copy. Never trust the extension supplied by the host.
    pub suffix: &'static str,
}

/// Choose a bounded preview. The name guides text highlighting and SVG detection.
/// The embedded font supplies glyphs for SVG text. Unsupported files can still be saved.
///
/// # Errors
/// Returns an error if the input exceeds the media transfer limit.
pub fn decode(name: &str, bytes: &[u8], font: &[u8]) -> Result<Preview, PreviewError> {
    if bytes.len() > MAX_MEDIA_PREVIEW_BYTES {
        return Err(PreviewError::TooLarge);
    }

    let is_svg = Path::new(name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"));
    if is_svg
        && bytes.len() <= MAX_SVG_BYTES
        && let Ok(text) = str::from_utf8(bytes)
        && let Some(image) = svg::render(text, font)
    {
        return Ok(Preview {
            content: Content::Image(image),
            suffix: ".txt",
        });
    }

    let (content, suffix) = match preview_kind(bytes) {
        Err(error) => {
            let suffix = if str::from_utf8(bytes).is_ok_and(|text| !text.contains('\0')) {
                ".txt"
            } else {
                ".bin"
            };
            (Content::Unavailable(error), suffix)
        }
        Ok(PreviewKind::Pdf) => (Content::Pdf, ".pdf"),
        Ok(PreviewKind::Image(format, suffix)) => {
            let image = match animation::decode(bytes, format) {
                Ok(Some(animation)) => Ok(Content::Animation(animation)),
                _ => raster(bytes, format).map(Content::Image),
            };

            let content = match image {
                Ok(content) => content,
                Err(ImageError::Limits(limit)) => {
                    Content::Unavailable(PreviewError::ImageLimit(limit))
                }
                Err(error) => Content::Unavailable(PreviewError::Image(error)),
            };

            (content, suffix)
        }
        Ok(PreviewKind::Text(text)) if is_svg => (Content::Text(text.to_owned()), ".txt"),
        Ok(PreviewKind::Text(text)) => {
            let content = text::render(name, text)
                .filter(|doc| !doc.lines.is_empty())
                .map_or_else(|| Content::Text(text.to_owned()), Content::Document);
            (content, ".txt")
        }
    };

    Ok(Preview { content, suffix })
}

enum PreviewKind<'input> {
    Text(&'input str),
    Image(ImageFormat, &'static str),
    Pdf,
}

fn preview_kind(bytes: &[u8]) -> Result<PreviewKind<'_>, PreviewError> {
    let (format, suffix) = match bytes {
        [137, b'P', b'N', b'G', 13, 10, 26, 10, ..] => (ImageFormat::Png, ".png"),
        [255, 216, 255, ..] => (ImageFormat::Jpeg, ".jpg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => (ImageFormat::Gif, ".gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => (ImageFormat::WebP, ".webp"),
        [b'B', b'M', _, _, _, _, 0, 0, 0, 0, _, _, _, _, ..] => (ImageFormat::Bmp, ".bmp"),
        [0, 0, 1, 0, ..] => (ImageFormat::Ico, ".ico"),
        [b'I', b'I', 42 | 43, 0, ..] | [b'M', b'M', 0, 42 | 43, ..] => (ImageFormat::Tiff, ".tiff"),
        [b'%', b'P', b'D', b'F', b'-', ..] => return Ok(PreviewKind::Pdf),
        _ => return preview_text(bytes).map(PreviewKind::Text),
    };

    Ok(PreviewKind::Image(format, suffix))
}

fn preview_text(bytes: &[u8]) -> Result<&str, PreviewError> {
    if bytes.len() > MAX_PREVIEW_BYTES {
        return Err(PreviewError::TooLarge);
    }
    let text = str::from_utf8(bytes)?;
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\r' | '\n' | '\t'))
    {
        return Err(PreviewError::Controls);
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::{Content, MAX_PREVIEW_BYTES, PreviewError, PreviewKind, text};
    use anyhow::Result;
    use image::ImageFormat;

    #[test]
    fn preserves_utf8_and_rejects_binary_controls_and_oversize() {
        let text = "界 e\u{301}\t\r\n";
        assert_eq!(super::preview_text(text.as_bytes()).unwrap(), text);
        assert!(matches!(
            super::preview_text(&[0xff]),
            Err(PreviewError::Binary(_))
        ));
        assert!(matches!(
            super::preview_text(b"\x1b[31m"),
            Err(PreviewError::Controls)
        ));

        super::preview_text(&vec![b'x'; MAX_PREVIEW_BYTES]).unwrap();
        assert!(matches!(
            super::preview_text(&vec![b'x'; MAX_PREVIEW_BYTES + 1]),
            Err(PreviewError::TooLarge)
        ));
    }

    #[test]
    fn selects_media_by_content_without_interpreting_markup() {
        assert!(matches!(
            super::preview_kind(b"\x89PNG\r\n\x1a\n"),
            Ok(PreviewKind::Image(ImageFormat::Png, ".png"))
        ));
        assert!(matches!(
            super::preview_kind(b"%PDF-1.7\n"),
            Ok(PreviewKind::Pdf)
        ));

        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
        assert!(
            matches!(super::preview_kind(svg.as_bytes()), Ok(PreviewKind::Text(text)) if text == svg)
        );
    }

    #[test]
    fn formats_text_through_the_preview_limit() -> Result<()> {
        for (name, prefix, last) in [
            ("notes.md", "a", "\n\n# End"),
            ("sample.rs", "// ", "\nfn end() {}"),
            ("data.tsv", "a", "\tend"),
        ] {
            let mut source = format!(
                "{prefix}{}{last}",
                "x".repeat(MAX_PREVIEW_BYTES - prefix.len() - last.len())
            );
            let Content::Document(doc) = super::decode(name, source.as_bytes(), &[])?.content
            else {
                anyhow::bail!("Expected formatted text for {name}");
            };
            let line = doc.lines.last().unwrap();
            match name {
                "notes.md" => assert_eq!(line.kind, text::Kind::Heading(1)),
                "sample.rs" => assert!(
                    line.spans
                        .iter()
                        .any(|span| span.style == text::Style::Keyword)
                ),
                _ => assert_eq!(line.spans[0].text, "end"),
            }
            source.push('x');
            assert!(matches!(
                super::decode(name, source.as_bytes(), &[])?.content,
                Content::Unavailable(PreviewError::TooLarge)
            ));
        }
        Ok(())
    }

    #[test]
    fn formats_tabular_data_within_its_cell_limit() -> Result<()> {
        let table = b"Name\tStatus\r\nJanuary\tShipped\r\n";
        let Content::Document(table) = super::decode("release.tsv", table, &[])?.content else {
            anyhow::bail!("Expected a table");
        };

        assert_eq!(table.lines.len(), 4);
        assert_eq!(table.lines[3].spans[0].text, "Shipped");
        assert_eq!(
            table.lines[3].kind,
            text::Kind::Cell {
                header: false,
                first: false
            }
        );

        let oversized = "Name\tStatus\n".repeat(257);
        assert!(
            matches!(super::decode("release.tsv", oversized.as_bytes(), &[])?.content, Content::Text(value) if value == oversized)
        );

        Ok(())
    }
}

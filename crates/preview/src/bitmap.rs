//! Decode still images and set the bounds shared with animation decoders.

use image::{ImageFormat, RgbaImage};
use std::io::Cursor;

/// Decode an image with the same size limits as a rendered PDF page.
///
/// # Errors
/// Returns an error for invalid image data or if the decoder exceeds its limits.
pub fn raster(bytes: &[u8], format: ImageFormat) -> image::ImageResult<RgbaImage> {
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits());
    Ok(reader.decode()?.into_rgba8())
}

pub(super) fn limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    limits
}

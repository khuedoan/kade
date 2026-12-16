//! Decode Kitty images within the terminal storage budget and reject indirect access in the
//! emulator.

use crate::{CellSize, Emulator, GridSize, Result};
use ghostty_vt::alloc::{Allocator, Bytes};
use ghostty_vt::kitty::graphics::{self, DecodePng, DecodedImage, ImageFormat};
use ghostty_vt::{Terminal, render};
use std::io::Cursor;

/// Limit image storage in bytes to leave room for text and both screens in an 8 MiB snapshot.
pub const IMAGE_LIMIT: usize = 3 * 1024 * 1024;
/// Maximum image width or height in pixels, checked before pixel allocation.
pub const MAX_SIDE: u32 = 4096;

/// A specific set of pixels in this terminal, including the animation frame.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ImageKey {
    id: u32,
    generation: u64,
}

/// The point in the cell paint order at which to draw an image.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ImageLayer {
    /// Behind cell backgrounds.
    BelowBackground,
    /// Between cell backgrounds and text.
    BelowText,
    /// On top of the text.
    AboveText,
}

/// An image region in integer pixels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImageRect {
    /// Horizontal and vertical offset from the origin.
    pub offset: (u32, u32),
    /// Width and height.
    pub size: (u32, u32),
}

/// Paint a region of an image relative to a cell in the current viewport.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ImagePlacement {
    /// Pixels to load from the terminal.
    pub key: ImageKey,
    /// Paint order relative to the text and background.
    pub layer: ImageLayer,
    /// Column and row. Either can be outside the viewport.
    pub anchor: (i32, i32),
    /// Columns and rows reserved for the image, including unused space.
    pub cells: (u32, u32),
    /// Crop from the original image.
    pub source: ImageRect,
    /// Destination relative to the anchor, in terminal pixels.
    pub target: ImageRect,
    pub(super) z: i32,
}

impl ImagePlacement {
    pub(super) const fn new(image: render::ImagePlacement) -> Self {
        Self {
            key: ImageKey {
                id: image.image_id,
                generation: image.image_generation,
            },
            layer: match image.layer {
                render::ImageLayer::BelowBackground => ImageLayer::BelowBackground,
                render::ImageLayer::BelowText => ImageLayer::BelowText,
                render::ImageLayer::AboveText => ImageLayer::AboveText,
            },
            anchor: (image.viewport_col, image.viewport_row),
            cells: (image.grid_cols, image.grid_rows),
            source: ImageRect {
                offset: (image.source_x, image.source_y),
                size: (image.source_width, image.source_height),
            },
            target: ImageRect {
                offset: (image.cell_offset_x, image.cell_offset_y),
                size: (image.pixel_width, image.pixel_height),
            },
            z: image.z,
        }
    }
}

pub(super) fn configure(terminal: &mut Terminal) -> Result<()> {
    graphics::set_png_decoder(Some(Box::new(Png)))?;
    terminal
        .set_kitty_image_from_file_allowed(false)?
        .set_kitty_image_temp_file_dir(None)?
        .set_kitty_image_from_shared_mem_allowed(false)?
        .set_kitty_image_storage_limit(IMAGE_LIMIT as u64)?
        .set_apc_max_bytes_kitty(Some(16384))?;

    if terminal.width_px()? == 0 || terminal.height_px()? == 0 {
        let grid = GridSize {
            columns: terminal.cols()?,
            rows: terminal.rows()?,
        };
        CellSize::default().resize(terminal, grid)?;
    }

    Ok(())
}

struct Png;

impl DecodePng for Png {
    fn decode_png(&mut self, alloc: &Allocator, bytes: &[u8]) -> Option<DecodedImage> {
        let (width, height, data) = decode(bytes, |size| Bytes::new_with_alloc(alloc, size).ok())?;
        Some(DecodedImage {
            width,
            height,
            data,
        })
    }
}

/// Decode a host PNG into width, height and packed RGBA pixels.
#[must_use]
pub fn decode_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    decode(bytes, |size| Some(vec![0; size]))
}

fn decode<B: AsMut<[u8]>>(
    bytes: &[u8],
    allocate: impl FnOnce(usize) -> Option<B>,
) -> Option<(u32, u32, B)> {
    let mut decoder =
        png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: IMAGE_LIMIT });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::ALPHA | png::Transformations::STRIP_16);

    let (width, height) = decoder.read_header_info().ok()?.size();
    let pixels = usize::try_from(width.checked_mul(height)?).ok()?;
    if width > MAX_SIDE || height > MAX_SIDE || pixels > IMAGE_LIMIT / 4 {
        return None;
    }

    let mut frame = decoder.read_info().ok()?;
    let mut data = allocate(pixels * 4)?;
    let rgba = data.as_mut();
    let info = frame.next_frame(rgba).ok()?;
    if (info.width, info.height) != (width, height) {
        return None;
    }

    match info.color_type {
        png::ColorType::Rgba => {}
        png::ColorType::GrayscaleAlpha => {
            for i in (0..pixels).rev() {
                let gray = rgba[2 * i];
                let alpha = rgba[2 * i + 1];
                rgba[4 * i..4 * i + 4].copy_from_slice(&[gray, gray, gray, alpha]);
            }
        }
        _ => return None,
    }

    frame.finish().ok()?;

    Some((width, height, data))
}

impl Emulator {
    /// Advance Kitty animations and return the next deadline on the caller's monotonic clock.
    ///
    /// # Errors
    /// Fails if the terminal cannot advance its image frames.
    pub fn tick_kitty_animations(&mut self, now_ms: u64) -> Result<Option<u64>> {
        let terminal = self.term.get();
        let next = terminal.tick_kitty_animations(now_ms)?;

        self.dirty |= next != self.kitty_frame_due
            || self
                .kitty_frame_due
                .is_some_and(|deadline| deadline <= now_ms);
        self.kitty_frame_due = next;

        Ok(next)
    }

    /// Return width, height and BGRA pixels for the requested image generation. Skip expired
    /// placements, invalid dimensions and malformed image buffers.
    pub fn image_bgra(&mut self, key: ImageKey) -> Option<(u32, u32, Vec<u8>)> {
        let term = self.term.get();
        let image = term.kitty_graphics().ok()?.image(key.id)?;
        let width = image.width().ok()?;
        let height = image.height().ok()?;
        if image.generation().ok()? != key.generation
            || !(1..=MAX_SIDE).contains(&width)
            || !(1..=MAX_SIDE).contains(&height)
        {
            return None;
        }

        let data = image.data().ok()?;
        let channels = match image.format().ok()? {
            ImageFormat::Gray => 1,
            ImageFormat::GrayAlpha => 2,
            ImageFormat::Rgb => 3,
            ImageFormat::Rgba => 4,
            _ => return None,
        };

        let pixels = usize::try_from(width * height).ok()?;
        if data.len() > IMAGE_LIMIT || data.len() != pixels * channels {
            return None;
        }

        let mut bgra = Vec::with_capacity(pixels * 4);
        for pixel in data.chunks_exact(channels) {
            let pixel = match *pixel {
                [g] => [g, g, g, 255],
                [g, a] => [g, g, g, a],
                [r, g, b] => [b, g, r, 255],
                [r, g, b, a] => [b, g, r, a],
                _ => unreachable!(),
            };
            bgra.extend_from_slice(&pixel);
        }

        Some((width, height, bgra))
    }
}

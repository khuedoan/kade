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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests;
    use anyhow::Result;
    use kade_protocol::terminal::Event;

    #[test]
    fn playing_kitty_frames_invalidate_the_cached_screen() -> Result<()> {
        let mut term = Emulator::try_new()?;
        term.feed(
            concat!(
                "\x1b_Ga=T,f=32,i=1,s=1,v=1,c=1,r=1;/wAA/w==\x1b\\",
                "\x1b_Ga=f,f=32,i=1,s=1,v=1,z=40;AAD//w==\x1b\\",
                "\x1b_Ga=a,i=1,r=1,z=30\x1b\\",
                "\x1b_Ga=a,i=1,s=3\x1b\\",
            )
            .as_bytes(),
        );

        assert_eq!(term.tick_kitty_animations(1000)?, Some(1030));
        let first = term.screen()?;
        assert_eq!(
            term.image_bgra(first.images[0].key),
            Some((1, 1, vec![0, 0, 255, 255]))
        );

        assert_eq!(term.tick_kitty_animations(1010)?, Some(1030));
        assert_eq!(term.screen()?, first);

        assert_eq!(term.tick_kitty_animations(1030)?, Some(1070));
        let second = term.screen()?;
        assert_eq!(term.image_bgra(first.images[0].key), None);
        assert_ne!(second.images[0].key, first.images[0].key);
        assert_eq!(
            term.image_bgra(second.images[0].key),
            Some((1, 1, vec![255, 0, 0, 255]))
        );

        term.feed(b"\x1b_Ga=a,i=1,s=1\x1b\\");
        assert_eq!(term.tick_kitty_animations(1070)?, None);

        Ok(())
    }

    #[test]
    fn direct_png_survives_chunked_output_and_reattachment() -> Result<()> {
        let mut live = Emulator::try_new()?;
        let bytes = concat!(
            "\x1b[2;3H\x1b_Ga=T,t=d,i=7,f=100,c=5,r=2,m=1;iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB\x1b\\",
            "\x1b_Gm=0;CAYAAAAfFcSJAAAADUlEQVR4nGP438PwHwAGpAKLG1fEOwAAAABJRU5ErkJggg==\x1b\\"
        );

        for part in bytes.as_bytes().chunks(7) {
            live.apply(Event::Output(part.to_vec()))?;
        }

        let mut restored = tests::attach(live.term.get())?;

        for term in [&mut live, &mut restored] {
            let screen = term.screen()?;
            assert_eq!(screen.images.len(), 1);
            let image = &screen.images[0];
            assert_eq!(image.anchor, (2, 1));
            assert_eq!(image.cells, (5, 2));
            assert_eq!(image.target.size, (45, 38));
            assert_eq!(
                term.image_bgra(image.key),
                Some((1, 1, vec![0, 140, 255, 255]))
            );

            term.feed(b"\x1b_Ga=d,d=A\x1b\\");
            assert_eq!(term.screen()?.images.len(), 0);
        }

        Ok(())
    }

    #[test]
    fn only_direct_images_are_allowed_on_both_screens() -> Result<()> {
        let mut emulator = Emulator::try_new()?;

        for switch in [b"".as_slice(), b"\x1b[?1049h", b"\x1b[?1049l\x1bc"] {
            emulator.feed(switch);
            let term = emulator.term.get();
            assert!(!term.is_kitty_image_from_file_allowed()?);
            assert!(!term.is_kitty_image_from_shared_mem_allowed()?);
            assert!(term.kitty_image_temp_file_dir()?.is_none());
            assert_eq!(term.kitty_image_storage_limit()?, IMAGE_LIMIT as u64);

            for medium in ["f", "t", "s"] {
                let seq = format!(
                    "\x1b_Ga=T,i=1,f=24,s=1,v=1,t={medium};L2thZGUtdGVzdC1kb2VzLW5vdC1leGlzdA==\x1b\\"
                );
                let reply = emulator.feed(seq.as_bytes());
                assert_eq!(
                    reply, b"\x1b_Gi=1;EINVAL: unsupported medium\x1b\\",
                    "medium={medium}"
                );
                assert_eq!(emulator.screen()?.images.len(), 0);
            }
        }

        Ok(())
    }

    #[test]
    fn oversized_png_is_rejected_and_normal_output_continues() -> Result<()> {
        let mut emulator = Emulator::try_new()?;

        let reply = emulator.feed(b"\x1b_Ga=T,i=7,f=100;iVBORw0KGgoAAAANSUhEUgAAEAEAAAABCAYAAACx4wBCAAAAJ0lEQVR4nO3BMQEAAADCoPVPbQ0PoAAAAAAAAAAAAAAAAAAAAIALA0AFAAFdEb2kAAAAAElFTkSuQmCC\x1b\\after");
        assert_eq!(reply, b"\x1b_Gi=7;EINVAL: invalid data\x1b\\");

        let screen = emulator.screen()?;
        assert_eq!(screen.images.len(), 0);
        assert_eq!(screen.grid_text(), "after");

        Ok(())
    }

    #[test]
    fn grayscale_png_keeps_alpha() -> Result<()> {
        let mut emulator = Emulator::try_new()?;
        emulator.feed(b"\x1b_Ga=T,i=1,f=100;iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAQAAABeK7cBAAAADUlEQVR4nGNg/H9CDgAEtAHnVWjrVAAAAABJRU5ErkJggg==\x1b\\");

        let image = emulator.screen()?.images[0];
        assert_eq!(
            emulator.image_bgra(image.key),
            Some((2, 1, vec![1, 1, 1, 255, 200, 200, 200, 30]))
        );

        Ok(())
    }
}

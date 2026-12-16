use crate::bitmap;
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::metadata::LoopCount;
use image::{AnimationDecoder, Frame, ImageFormat, ImageResult};
use std::io::Cursor;

const MAX_FRAME_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FRAMES: usize = 120;

/// A bounded set of composed image frames in playback order.
pub struct Animation {
    frames: Vec<Frame>,
    loops: LoopCount,
}

impl Animation {
    /// Consume the animation and return its frames and loop count.
    #[must_use]
    pub fn into_parts(self) -> (Vec<Frame>, LoopCount) {
        (self.frames, self.loops)
    }
}

pub(super) fn decode(bytes: &[u8], format: ImageFormat) -> ImageResult<Option<Animation>> {
    use image::ImageDecoder as _;

    let input = Cursor::new(bytes);
    let mut limits = bitmap::limits();
    limits.max_alloc = Some(MAX_FRAME_BYTES);

    match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(input)?;
            decoder.set_limits(limits)?;
            collect(decoder.dimensions(), decoder)
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::with_limits(input, limits)?;
            if !decoder.is_apng()? {
                return Ok(None);
            }

            collect(decoder.dimensions(), decoder.apng()?)
        }
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(input)?;
            if !decoder.has_animation() {
                return Ok(None);
            }

            let (width, height) = decoder.dimensions();
            limits.check_dimensions(width, height)?;
            collect((width, height), decoder)
        }
        _ => Ok(None),
    }
}

fn collect<'frames>(
    (width, height): (u32, u32),
    decoder: impl AnimationDecoder<'frames>,
) -> ImageResult<Option<Animation>> {
    let pixels = u64::from(width) * u64::from(height);
    let capacity = (MAX_FRAME_BYTES / 4)
        .checked_div(pixels)
        .unwrap_or_default();
    let limit = MAX_FRAMES.min(usize::try_from(capacity).unwrap_or(usize::MAX));
    if limit < 2 {
        return Ok(None);
    }

    let loops = decoder.loop_count();
    let mut frames = Vec::new();
    for frame in decoder.into_frames() {
        if frames.len() == limit {
            return Ok(None);
        }

        frames.push(frame?);
    }

    Ok((frames.len() > 1).then_some(Animation { frames, loops }))
}

#[cfg(test)]
mod tests {
    use crate::Content;
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, Rgba, RgbaImage};

    #[test]
    fn animated_gif_keeps_frame_pixels_and_delays() -> anyhow::Result<()> {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            encoder.set_repeat(Repeat::Infinite)?;

            for (pixel, delay) in [(Rgba([255, 0, 0, 255]), 20), (Rgba([0, 0, 255, 255]), 40)] {
                encoder.encode_frame(Frame::from_parts(
                    RgbaImage::from_pixel(1, 1, pixel),
                    0,
                    0,
                    Delay::from_numer_denom_ms(delay, 1),
                ))?;
            }
        }

        let decoded = crate::decode("sample.gif", &bytes, &[])?;
        let Content::Animation(animation) = decoded.content else {
            anyhow::bail!("Expected an animated GIF");
        };

        assert_eq!(decoded.suffix, ".gif");
        assert_eq!(animation.frames.len(), 2);
        assert_eq!(animation.frames[0].buffer().as_raw(), &[255, 0, 0, 255]);
        assert_eq!(animation.frames[1].buffer().as_raw(), &[0, 0, 255, 255]);
        assert_eq!(animation.frames[1].delay().numer_denom_ms(), (40, 1));

        Ok(())
    }
}

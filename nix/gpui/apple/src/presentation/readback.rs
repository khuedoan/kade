//! Copy small diagnostic rectangles in the same command buffer as the scene.
//! The CPU reads shared memory only after Metal reports completion.

use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{
    MTLBlitCommandEncoder, MTLBuffer, MTLCommandBuffer, MTLCommandEncoder, MTLDevice, MTLOrigin,
    MTLPixelFormat, MTLResourceOptions, MTLSize, MTLTexture,
};
use std::slice;

/// A rectangle in device pixels. A missing horizontal position centers it.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub left: Option<usize>,
    pub top: usize,
    pub width: usize,
    pub height: usize,
}

struct Region {
    origin: MTLOrigin,
    size: MTLSize,
    stride: usize,
    bytes: usize,
}

impl Sample {
    fn region(self, width: usize, height: usize) -> Option<Region> {
        let last_x = width.checked_sub(self.width)?;
        let x = self.left.unwrap_or(last_x / 2);
        if x > last_x || self.top > height.checked_sub(self.height)? {
            return None;
        }

        let stride = self.width.checked_mul(4)?.checked_next_multiple_of(256)?;
        let bytes = stride.checked_mul(self.height)?;
        if bytes == 0 || bytes > 1024 * 1024 {
            return None;
        }

        Some(Region {
            origin: MTLOrigin {
                x,
                y: self.top,
                z: 0,
            },
            size: MTLSize {
                width: self.width,
                height: self.height,
                depth: 1,
            },
            stride,
            bytes,
        })
    }
}

pub(super) struct Readback {
    region: Region,
    buffer: Retained<ProtocolObject<dyn MTLBuffer>>,
}

impl Readback {
    pub(super) fn encode(
        sample: Sample,
        device: &ProtocolObject<dyn MTLDevice>,
        texture: &ProtocolObject<dyn MTLTexture>,
        commands: &ProtocolObject<dyn MTLCommandBuffer>,
    ) -> Option<Self> {
        if texture.pixelFormat() != MTLPixelFormat::BGRA8Unorm {
            return None;
        }
        let region = sample.region(texture.width(), texture.height())?;
        let buffer = device
            .newBufferWithLength_options(region.bytes, MTLResourceOptions::StorageModeShared)?;
        let encoder = commands.blitCommandEncoder()?;

        // SAFETY: This is the drawable's 2D BGRA texture. The region fits
        // mip zero and the aligned destination. The command buffer retains
        // the resources. The completion block also holds the buffer.
        unsafe {
            encoder.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                texture, 0, 0, region.origin, region.size, &buffer, 0, region.stride, 0,
            );
        }
        encoder.endEncoding();
        Some(Self { region, buffer })
    }

    /// The owner calls this only from the completion handler after a successful blit.
    pub(super) fn pixels(&self) -> Vec<u32> {
        let region = &self.region;
        let start = self.buffer.contents().cast::<u32>().as_ptr();
        let mut pixels = Vec::with_capacity(region.size.width * region.size.height);

        // Read initialized texels only. Padding between rows can be uninitialized.
        for row in 0..region.size.height {
            // SAFETY: Metal shared memory is page aligned and coherent at
            // command completion. The buffer is retained through this copy.
            let row = unsafe {
                slice::from_raw_parts(start.add(row * (region.stride / 4)), region.size.width)
            };
            pixels.extend_from_slice(row);
        }
        pixels
    }
}

#[cfg(test)]
mod tests {
    use super::Sample;

    #[test]
    fn readback_cannot_escape_the_texture_or_memory_budget() {
        let strip = Sample {
            left: None,
            top: 2,
            width: 24,
            height: 2,
        };
        let region = strip.region(661, 4).expect("just fits");
        assert_eq!(region.origin.x, 318);
        assert_eq!(region.bytes, 512);
        assert!(strip.region(23, 4).is_none());
        assert!(strip.region(24, 3).is_none());
        assert!(
            Sample {
                left: Some(usize::MAX),
                ..strip
            }
            .region(640, 480)
            .is_none()
        );
        assert!(Sample { width: 0, ..strip }.region(640, 480).is_none());
        assert!(
            Sample {
                width: usize::MAX,
                ..strip
            }
            .region(usize::MAX, 480)
            .is_none()
        );
        assert!(
            Sample {
                width: 2048,
                height: 2048,
                ..strip
            }
            .region(4096, 4096)
            .is_none()
        );
    }
}

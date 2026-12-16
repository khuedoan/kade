//! File previews and rasterized PDF pages must obey the same size limits.

use anyhow::{Result, bail};
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageError, ImageFormat};
use kade_preview::Content;

fn png(width: u32, height: u32) -> Result<Vec<u8>> {
    use image::ImageEncoder as _;

    let mut bytes = Vec::new();
    let data = vec![9; usize::try_from(width * height)?];
    PngEncoder::new(&mut bytes).write_image(&data, width, height, ExtendedColorType::L8)?;
    Ok(bytes)
}

#[test]
fn files_and_pages_share_the_same_dimension_limit() -> Result<()> {
    for (width, height) in [(4096, 1), (1, 4096)] {
        let data = png(width, height)?;
        let page = kade_preview::raster(&data, ImageFormat::Png)?;
        let Content::Image(file) = kade_preview::decode("image.png", &data, &[])?.content else {
            bail!("Expected a still image");
        };
        assert_eq!(file.dimensions(), (width, height));
        assert_eq!(file, page);
    }

    for (width, height) in [(4097, 1), (1, 4097)] {
        let data = png(width, height)?;
        let error = kade_preview::raster(&data, ImageFormat::Png).unwrap_err();
        assert!(matches!(error, ImageError::Limits(_)));
        let Content::Unavailable(message) = kade_preview::decode("image.png", &data, &[])?.content
        else {
            bail!("Expected an image limit message");
        };
        assert!(
            matches!(message, kade_preview::PreviewError::ImageLimit(_)),
            "{message}"
        );
    }

    Ok(())
}

//! Compare controls, borders and flat fills. Skip text rasterized by system fonts.

use super::Platform;
use anyhow::{Result, bail, ensure};
use image::RgbaImage;

pub(super) fn compare(
    platform: Platform,
    theme: &str,
    label: &str,
    image: &RgbaImage,
) -> Result<()> {
    let (find, floating): (&[u8], &[u8]) = match (platform, theme) {
        (Platform::Mac, "dark") => (
            include_bytes!("macos/dark/find.png"),
            include_bytes!("macos/dark/float.png"),
        ),
        (Platform::Mac, "light") => (
            include_bytes!("macos/light/find.png"),
            include_bytes!("macos/light/float.png"),
        ),
        (Platform::Linux, "dark") => (
            include_bytes!("linux/dark/find.png"),
            include_bytes!("linux/dark/float.png"),
        ),
        (Platform::Linux, "light") => (
            include_bytes!("linux/light/find.png"),
            include_bytes!("linux/light/float.png"),
        ),
        _ => bail!("no reviewed controls for {theme}"),
    };

    let (bytes, region) = match label {
        "find" => (find, (992..1136, 6..88)),
        "float" => (floating, (786..972, 58..124)),
        _ => return Ok(()),
    };
    let reference = image::load_from_memory(bytes)?.into_rgba8();
    ensure!(
        reference.dimensions() == image.dimensions(),
        "invalid {label} baseline size"
    );

    for (columns, rows) in [
        (0..240, 6..42),
        (0..240, 492..536),
        region,
        (0..1136, 282..288),
    ] {
        let pixels = rows.flat_map(|y| columns.clone().map(move |x| (x, y)));
        for (x, y) in pixels {
            // The sidebar's “Filter” label uses the system font on both platforms.
            if (40..76).contains(&x) && (502..520).contains(&y) {
                continue;
            }
            let actual = image.get_pixel(x, y).0;
            let expected = reference.get_pixel(x, y).0;
            let mut channels = actual.into_iter().zip(expected);
            ensure!(
                channels.all(|(a, b)| a.abs_diff(b) <= 8),
                "{label} ({x}, {y}) was {actual:?}, expected {expected:?}"
            );
        }
    }
    Ok(())
}

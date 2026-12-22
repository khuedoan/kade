//! Device-pixel scene ID shared by the trace overlay and the capture reader.
//!
//! Center two rows of twelve 2 × 2 swatches just below the top edge. Guard
//! colors and a checksum reject clipped, occluded and damaged markers.

pub(crate) const ENABLE: &str = "KADE_UI_SCENE_MARKER";
pub(crate) const SIDE: u16 = 2;
pub(crate) const WIDTH: u16 = 12 * SIDE;
pub(crate) const TOP: u16 = 2;

pub(crate) fn swatches(id: u32) -> [u8; 12] {
    let bytes = id.to_be_bytes();
    let checksum = bytes.into_iter().fold(0, |sum, byte| sum ^ byte);
    let mut colors = [0; 12];
    colors[1] = u8::MAX;

    for (pair, byte) in colors[2..]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(bytes.into_iter().chain([checksum]))
    {
        pair[0] = (byte & 0xf0) + 8;
        pair[1] = (byte << 4) + 8;
    }

    colors
}

/// Read two rows of RGB pixels, ignoring alpha. Small conversion errors are
/// allowed, but every channel of every pixel must agree with the decoded ID.
#[cfg(any(test, target_os = "macos"))]
pub(crate) fn decode(pixels: &[u32]) -> Option<u32> {
    let width = usize::from(WIDTH);
    if pixels.len() != width * usize::from(SIDE) {
        return None;
    }

    let mut id = 0;
    for index in 2..10 {
        let green = (pixels[index * usize::from(SIDE)] >> 8) & 0xff;
        id = (id << 4) | (green >> 4);
    }

    let colors = swatches(id);
    let consistent = pixels.iter().enumerate().all(|(index, pixel)| {
        let expected = colors[index % width / usize::from(SIDE)];
        let [_, red, green, blue] = pixel.to_be_bytes();
        [red, green, blue]
            .into_iter()
            .all(|value| value.abs_diff(expected) <= 4)
    });
    (id != 0 && consistent).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(id: u32) -> Vec<u32> {
        let row = swatches(id).map(|gray| u32::from_be_bytes([255, gray, gray, gray]));
        let pixels: Vec<_> = row.into_iter().flat_map(|pixel| [pixel; 2]).collect();
        pixels.repeat(2)
    }

    #[test]
    fn scene_id_survives_rounding_but_not_corruption() {
        for id in [1, 0x0123_4567, 0x89ab_cdef, u32::MAX] {
            let mut pixels = marker(id);
            assert_eq!(decode(&pixels), Some(id));
            pixels[9] += 0x04_04_04;
            assert_eq!(decode(&pixels), Some(id));
            pixels[9] += 1;
            assert_eq!(decode(&pixels), None);
        }

        let mut damaged = marker(0x0123_4567);
        damaged[..4].fill(0);
        assert_eq!(decode(&damaged), None);
        assert_eq!(decode(&marker(0)), None);
        assert_eq!(decode(&marker(1)[1..]), None);

        let mut wrong_id = marker(1);
        let other = marker(2);
        for row in [0, usize::from(WIDTH)] {
            wrong_id[row + 18..row + 20].copy_from_slice(&other[row + 18..row + 20]);
        }
        assert_eq!(decode(&wrong_id), None);
    }
}

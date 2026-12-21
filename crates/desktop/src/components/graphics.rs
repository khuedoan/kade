use crate::components::Metrics;
use gpui::{Bounds, Corners, Pixels, RenderImage, Window, point, size};
use kade_terminal::graphics::{ImageKey, ImageLayer, ImagePlacement};
use kade_terminal::{CellSize, Emulator};
use std::collections::HashMap;
use std::ops::Deref;
use std::sync::{Arc, Once};

/// A terminal frame and the image textures needed to paint it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Screen {
    frame: Arc<kade_terminal::Screen>,
    viewport: Arc<()>,
    textures: HashMap<ImageKey, Arc<RenderImage>>,
}

impl Deref for Screen {
    type Target = kade_terminal::Screen;

    fn deref(&self) -> &Self::Target {
        &self.frame
    }
}

impl Screen {
    /// Reuse the previous screen for the same frame. On a new frame, reuse unchanged image
    /// generations and decode new ones from the emulator.
    pub(crate) fn new(
        frame: Arc<kade_terminal::Screen>,
        terminal: &mut Emulator,
        previous: Option<&Arc<Self>>,
    ) -> Arc<Self> {
        if let Some(previous) = previous
            && Arc::ptr_eq(&frame, &previous.frame)
        {
            return Arc::clone(previous);
        }

        let mut textures = HashMap::new();
        for placement in &frame.images {
            let key = placement.key;
            if textures.contains_key(&key) {
                continue;
            }

            if let Some(texture) = previous.and_then(|screen| screen.textures.get(&key)) {
                textures.insert(key, Arc::clone(texture));
            } else if let Some((width, height, pixels)) = terminal.image_bgra(key)
                && let Some(buffer) = texture_pixels(width, height, &pixels)
            {
                let texture = RenderImage::new([image::Frame::new(buffer)]);
                textures.insert(key, Arc::new(texture));
            }
        }

        Arc::new(Self {
            frame,
            viewport: previous.map_or_else(Arc::default, |old| Arc::clone(&old.viewport)),
            textures,
        })
    }

    pub(super) fn viewport_id(&self) -> gpui::ElementId {
        ("terminal-viewport", Arc::as_ptr(&self.viewport).addr()).into()
    }

    pub(super) fn paint_images(
        &self,
        layer: ImageLayer,
        bounds: Bounds<Pixels>,
        metrics: &Metrics,
        window: &mut Window,
    ) {
        for placement in self.images.iter().filter(|p| p.layer == layer) {
            let Some(texture) = self.textures.get(&placement.key) else {
                continue;
            };
            let Some((crop, full)) = image_bounds(placement, texture, self.cell_pixels, metrics)
            else {
                continue;
            };

            paint_image(
                window,
                crop + bounds.origin,
                full + bounds.origin,
                Arc::clone(texture),
                0,
            );
        }
    }
}

pub(super) fn paint_image(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    image_bounds: Bounds<Pixels>,
    image: Arc<RenderImage>,
    frame: usize,
) {
    static REPORT: Once = Once::new();

    if window
        .paint_image(
            bounds,
            image_bounds,
            Corners::default(),
            image,
            frame,
            false,
        )
        .is_err()
    {
        REPORT.call_once(|| tracing::warn!("Cannot paint image"));
    }
}

// GPUI uses bilinear sampling in a shared atlas. Repeat the outer texels so
// enlarged images do not blend with empty space or a neighboring tile.
fn texture_pixels(width: u32, height: u32, pixels: &[u8]) -> Option<image::RgbaImage> {
    let stride = width as usize * 4;
    let outer = stride + 8;
    let mut padded = Vec::with_capacity(outer * (height as usize + 2));
    padded.resize(outer, 0);

    for row in pixels.chunks_exact(stride) {
        padded.extend_from_slice(&row[..4]);
        padded.extend_from_slice(row);
        padded.extend_from_slice(&row[stride - 4..]);
    }

    padded.copy_within(outer..2 * outer, 0);
    padded.extend_from_within(padded.len() - outer..);

    image::RgbaImage::from_raw(width + 2, height + 2, padded)
}

fn image_bounds(
    p: &ImagePlacement,
    texture: &RenderImage,
    cell_pixels: CellSize,
    metrics: &Metrics,
) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
    let (source_width, source_height) = p.source.size;
    if source_width == 0 || source_height == 0 {
        return None;
    }

    let cell_width = f64::from(metrics.cell_width);
    let line_height = f64::from(metrics.line_height);
    let x = cell_width / f64::from(cell_pixels.width.get());
    let y = line_height / f64::from(cell_pixels.height.get());

    let origin = point(
        Pixels::from(cell_width.mul_add(f64::from(p.anchor.0), f64::from(p.target.offset.0) * x)),
        Pixels::from(line_height.mul_add(f64::from(p.anchor.1), f64::from(p.target.offset.1) * y)),
    );
    let width = f64::from(p.target.size.0) * x;
    let height = f64::from(p.target.size.1) * y;
    let crop = Bounds::new(origin, size(Pixels::from(width), Pixels::from(height)));

    let sx = width / f64::from(source_width);
    let sy = height / f64::from(source_height);
    let pixels = texture.size(0);
    let full = Bounds::new(
        origin
            - point(
                Pixels::from((f64::from(p.source.offset.0) + 1.) * sx),
                Pixels::from((f64::from(p.source.offset.1) + 1.) * sy),
            ),
        size(
            Pixels::from(f64::from(pixels.width.0) * sx),
            Pixels::from(f64::from(pixels.height.0) * sy),
        ),
    );

    Some((crop, full))
}

use crate::components::Metrics;
use gpui::{Bounds, Corners, Pixels, RenderImage, Window, point, size};
use kade_terminal::graphics::{ImageKey, ImageLayer, ImagePlacement};
use kade_terminal::{CellSize, Emulator};
use std::collections::HashMap;
use std::ops::Deref;
use std::sync::{Arc, Once};
use std::time::Duration;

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
                let texture = RenderImage::from_frames([buffer]);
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
fn texture_pixels(width: u32, height: u32, pixels: &[u8]) -> Option<gpui::ImageFrame> {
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

    gpui::ImageFrame::from_bgra(width + 2, height + 2, padded, Duration::ZERO).ok()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::font::FontSize;
    use gpui::px;
    use kade_terminal::GridSize;

    #[test]
    fn viewport_identity_follows_live_frames_and_resets_with_the_terminal() {
        let mut term = Emulator::try_new().unwrap();
        let first = Screen::new(term.screen().unwrap(), &mut term, None);
        term.feed(b"new output");
        let next = Screen::new(term.screen().unwrap(), &mut term, Some(&first));
        assert_eq!(first.viewport_id(), next.viewport_id());

        let replay = Screen::new(term.screen().unwrap(), &mut term, None);
        assert_ne!(next.viewport_id(), replay.viewport_id());
        assert_eq!(next, replay);
    }

    #[test]
    fn floating_margins_follow_the_visible_background_through_a_partial_redraw() {
        let mut term = Emulator::try_new().unwrap();
        term.resize(GridSize {
            columns: 10,
            rows: 6,
        })
        .unwrap();
        term.feed(b"\x1b[?1049h\x1b[48;2;20;21;27m\x1b[2J\x1b[0m");
        let initial = Screen::new(term.screen().unwrap(), &mut term, None);
        assert_eq!(initial.margin_background(), 0x14_15_1b);

        term.resize(GridSize {
            columns: 13,
            rows: 6,
        })
        .unwrap();
        let wider = Screen::new(term.screen().unwrap(), &mut term, Some(&initial));
        assert_eq!(wider.margin_background(), initial.margin_background());
        let remounted = Screen::new(term.screen().unwrap(), &mut term, None);
        assert_eq!(remounted.margin_background(), wider.margin_background());

        term.feed(b"\x1b[48;2;20;21;27m\x1b[2K\x1b[3;1H\x1b[2K\x1b[5;1H\x1b[2K\x1b[0m");
        let partial = Screen::new(term.screen().unwrap(), &mut term, Some(&wider));
        assert_eq!(partial.margin_background(), initial.margin_background());

        term.resize(GridSize {
            columns: 14,
            rows: 6,
        })
        .unwrap();
        let mixed = Screen::new(term.screen().unwrap(), &mut term, Some(&partial));
        assert_eq!(mixed.margin_background(), initial.margin_background());

        term.feed(b"\x1b[2J");
        let clear = Screen::new(term.screen().unwrap(), &mut term, Some(&mixed));
        assert_eq!(clear.margin_background(), initial.background);
    }

    #[test]
    fn draws_kitty_images_at_unicode_placeholders() {
        let mut terminal = Emulator::try_new().unwrap();
        terminal
            .resize_with_cells(
                GridSize {
                    columns: 10,
                    rows: 5,
                },
                CellSize::new(10, 10).unwrap(),
            )
            .unwrap();

        terminal.feed(
            concat!(
                "\x1b_Ga=T,t=d,f=24,i=1,p=1,s=1,v=2,U=1,c=2,r=1,q=2;////////\x1b\\",
                "\x1b[2;4H\x1b[38;5;1;58;5;1m\u{10eeee}\u{10eeee}",
            )
            .as_bytes(),
        );

        let screen = Screen::new(terminal.screen().unwrap(), &mut terminal, None);
        let image = &screen.images[0];
        assert_eq!(image.anchor, (3, 1));
        assert_eq!(image.cells, (2, 1));
        assert_eq!(image.target.size, (5, 10));
        assert_eq!(screen.textures.len(), 1);
        assert!(screen.spans().all(|span| !span.text.contains('\u{10eeee}')));
    }

    #[test]
    fn cropped_images_scroll_with_their_anchor_and_keep_their_layer() {
        let mut terminal = Emulator::try_new().unwrap();
        terminal
            .resize(GridSize {
                columns: 20,
                rows: 4,
            })
            .unwrap();

        terminal
            .feed(b"\x1b[2;1H\x1b_Ga=T,f=24,s=2,v=1,i=1,x=1,w=1,h=1,c=2,r=1,z=-2;/wAAAP8A\x1b\\");
        let screen = Screen::new(terminal.screen().unwrap(), &mut terminal, None);
        let image = &screen.images[0];
        assert_eq!(image.layer, ImageLayer::BelowText);

        let texture = &screen.textures[&image.key];
        let metrics = FontSize::from_points(14).metrics("Fira Mono");
        let (crop, full) = image_bounds(image, texture, screen.cell_pixels, &metrics).unwrap();
        assert_eq!(crop.origin, point(px(0.), px(19.)));
        assert_eq!(full.origin.x, px(-34.));
        assert_eq!(full.size.width, px(68.));

        terminal.feed(b"\x1b[4;1H\n");
        assert_eq!(terminal.screen().unwrap().images[0].anchor.1, 0);
        terminal.scroll(-1);
        assert_eq!(terminal.screen().unwrap().images[0].anchor.1, 1);
    }

    #[test]
    fn image_bounds_follow_cells_and_same_id_can_replace_pixels() {
        let mut terminal = Emulator::try_new().unwrap();
        terminal.feed(b"\x1b[2;3H\x1b_Ga=T,t=d,f=24,s=1,v=1,i=42,q=2,c=10,r=4;/4wA\x1b\\");
        let first = Screen::new(terminal.screen().unwrap(), &mut terminal, None);
        let image = &first.images[0];
        let texture = &first.textures[&image.key];
        assert_eq!(texture.as_bytes(0).unwrap(), [0, 140, 255, 255].repeat(9));

        let metrics = FontSize::from_points(14).metrics("Fira Mono");
        let (crop, full) = image_bounds(image, texture, first.cell_pixels, &metrics).unwrap();
        assert_eq!(
            crop,
            Bounds::new(point(px(17.), px(19.)), size(px(85.), px(76.)))
        );
        assert_eq!(
            full,
            Bounds::new(point(px(-68.), px(-57.)), size(px(255.), px(228.)))
        );

        terminal.feed(b"more output");
        let second = Screen::new(terminal.screen().unwrap(), &mut terminal, Some(&first));
        assert_eq!(first.textures, second.textures);

        terminal.feed(b"\x1b_Ga=T,t=d,f=24,s=1,v=1,i=42,q=2,c=10,r=4;AP8A\x1b\\");
        let third = Screen::new(terminal.screen().unwrap(), &mut terminal, Some(&second));
        let texture = &third.textures[&third.images[0].key];
        assert_eq!(texture.as_bytes(0).unwrap(), [0, 255, 0, 255].repeat(9));
    }
}

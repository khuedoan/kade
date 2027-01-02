//! Check the rendered desktop on the main thread with GPUI's simulated clock.

mod attention;
mod frames;
mod overview;
mod panes;

use anyhow::Result;
use gpui::{AppContext as _, TestAppContext};
use kade_app::scene;
use std::env;
use std::path::Path;
use std::sync::Arc;

fn main() -> Result<()> {
    let filter = env::var("KADE_FRAME_CASE").ok();
    if let Some(root) = env::var_os("KADE_FRAME_REPLAY") {
        return frames::replay(Path::new(&root), filter.as_deref());
    }

    let platform = gpui_platform::current_platform(true);
    if filter.is_none() {
        attention::check(platform.text_system())?;

        let mut cx = TestAppContext::builder()
            .with_text_system(platform.text_system())
            .with_assets(Arc::new(kade_app::Icons))
            .with_renderer_factory(gpui_platform::current_headless_renderer)
            .build();
        cx.update(scene::prepare);

        overview::run(&mut cx)?;
        panes::run(&mut cx)?;
    }

    frames::run(&platform.text_system(), filter.as_deref())
}

fn screenshot(cx: &mut TestAppContext, window: gpui::AnyWindowHandle) -> Result<image::RgbaImage> {
    // Read the scene just measured without delivering another scheduled frame.
    let frame = cx.update_window(window, |_, window, _| window.render_to_image())??;
    let size = frame.size();
    let mut pixels = frame.into_bytes();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    image::RgbaImage::from_raw(size.width.into(), size.height.into(), pixels)
        .ok_or_else(|| anyhow::anyhow!("incomplete screenshot"))
}

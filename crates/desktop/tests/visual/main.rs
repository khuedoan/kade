//! Check the rendered desktop on the main thread with GPUI's simulated clock.

mod attention;
mod frames;
mod overview;
mod panes;

use anyhow::Result;
use gpui::HeadlessAppContext;
use kade_desktop::scene;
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

        let mut cx = HeadlessAppContext::with_platform(
            platform.text_system(),
            Arc::new(kade_desktop::Icons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(scene::prepare);

        overview::run(&mut cx)?;
        panes::run(&mut cx)?;
    }

    frames::run(&platform.text_system(), filter.as_deref())
}

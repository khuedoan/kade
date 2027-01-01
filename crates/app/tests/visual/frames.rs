//! Check the images Kade actually paints before, during and after each input.
//! Simulated refreshes exercise rendering. They cannot measure display latency.

mod desktop;
mod evidence;
mod panes;
mod replies;
mod review;

use self::desktop::Desktop;
use self::evidence::Report;
use self::review::Baseline;
use anyhow::{Result, ensure};
use gpui::PlatformTextSystem;
use std::env;
use std::path::Path;
use std::sync::Arc;

const ZOOM: &str = if cfg!(target_os = "macos") {
    "cmd-shift-enter"
} else {
    "alt-f"
};

pub(super) fn run(text: &Arc<dyn PlatformTextSystem>, filter: Option<&str>) -> Result<()> {
    cases(filter, |case, theme, percent| {
        let baseline = Baseline::try_new(env::consts::OS, theme, percent)?;
        let mut report = Report::try_new(case, baseline)?;
        let mut desktop = Desktop::open(Arc::clone(text), theme, f32::from(percent) / 100.)?;
        panes::check(&mut desktop, &mut report)?;
        if case == "dark-100" {
            replies::check(&mut desktop, &mut report)?;
        }
        report.finish()
    })
}

pub(super) fn replay(root: &Path, filter: Option<&str>) -> Result<()> {
    let platform = env::var("KADE_FRAME_PLATFORM").unwrap_or_else(|_| env::consts::OS.to_owned());
    cases(filter, |case, theme, percent| {
        Baseline::try_new(&platform, theme, percent)?.replay(&root.join(case))
    })
}

fn cases(
    filter: Option<&str>,
    mut check: impl FnMut(&str, &'static str, u16) -> Result<()>,
) -> Result<()> {
    use anyhow::Context as _;

    let mut matched = false;
    for theme in ["dark", "light"] {
        for percent in [100_u16, 125, 150, 200] {
            let case = format!("{theme}-{percent}");
            if filter.is_some_and(|requested| requested != case) {
                continue;
            }

            check(&case, theme, percent).with_context(|| case)?;
            matched = true;
        }
    }

    ensure!(matched, "invalid KADE_FRAME_CASE {filter:?}");
    Ok(())
}

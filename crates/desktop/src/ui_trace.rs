#[cfg(target_os = "macos")]
#[path = "ui_trace/metal.rs"]
pub(crate) mod metal;

use anyhow::Result;
#[cfg(target_os = "macos")]
use nix::libc;
use nix::time::{ClockId, clock_gettime};
use serde::{Deserialize, Serialize};

pub(crate) const TRACE_PATH: &str = "KADE_UI_TRACE";

#[derive(Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub(crate) enum Event {
    Input {
        id: u64,
        start: u64,
        end: u64,
        kind: String,
        invalidated: bool,
    },
    Draw {
        start: u64,
        end: u64,
    },

    Scene {
        id: u32,
        at: u64,
    },

    Frame {
        dirty: Option<u64>,
        draw_start: u64,
        draw_end: u64,
        submit_start: u64,
        submit_end: u64,
    },

    #[cfg(target_os = "macos")]
    Metal(metal::Feedback),

    Clock {
        id: u32,
    },
    Submitted {
        start: u64,
        end: u64,
    },
    Presented {
        start: u64,
        at: u64,
        refresh: u32,
        sequence: u64,
        flags: u32,
    },
    Discarded {
        start: u64,
    },

    Flushed {
        through: u64,
    },
    Lost {
        count: u64,
    },
}

pub(crate) fn monotonic_nanos() -> Result<u64> {
    // On Darwin, Instant and Metal pause during sleep. CLOCK_MONOTONIC
    // includes sleep, which would move the dispatch clock after wake.
    #[cfg(target_os = "macos")]
    let clock = ClockId::from_raw(libc::CLOCK_UPTIME_RAW);
    #[cfg(not(target_os = "macos"))]
    let clock = ClockId::CLOCK_MONOTONIC;
    let time = clock_gettime(clock)?;
    Ok(u64::try_from(time.tv_sec())? * 1_000_000_000 + u64::try_from(time.tv_nsec())?)
}

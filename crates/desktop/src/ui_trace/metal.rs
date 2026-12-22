//! Timestamps are monotonic nanoseconds. The attempt ID joins the independent
//! CPU, GPU and compositor callbacks even if they arrive in another order.

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub(crate) enum Feedback {
    Refresh {
        callback: u64,
        previous: Option<u64>,
        target: Option<u64>,
    },
    Acquire {
        start: u64,
        end: u64,
        background: bool,
        drawable: Option<u64>,
    },
    Attempt {
        id: u64,
        start: u64,
        ready: Option<u64>,
        end: u64,
        outcome: Outcome,
    },
    Completed {
        id: u64,
        gpu_start: Option<u64>,
        gpu_end: Option<u64>,
        callback: u64,
        success: bool,
        scene: Option<u32>,
        probe: Option<Probe>,
    },
    Skipped {
        id: u64,
        callback: u64,
    },
    Presented {
        id: u64,
        at: Option<u64>,
        callback: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum Outcome {
    Submitted {
        drawable: u64,
        maximum_drawables: usize,
        commit: u64,
    },
    Deferred,
    Discarded,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Probe {
    pub signature: u64,
    pub matches: usize,
    pub first: Option<usize>,
    pub last: Option<usize>,
}

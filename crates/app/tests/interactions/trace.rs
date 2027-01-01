//! Compare each observed image to its independently specified scene.
//!
//! Use monotonic nanoseconds and device pixels. Record every refresh, including
//! refreshes with no new submission. Intervening redraws have no sequence ID.

mod inspect;
mod scene;

pub(crate) use inspect::inspect;
pub(crate) use scene::{Bounds, Marker, Scene};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Trace {
    pub(crate) revision: String,
    pub(crate) seed: u64,
    pub(crate) evidence: Evidence,
    pub(crate) workload: Workload,
    pub(crate) link: Link,
    pub(crate) inputs: Vec<Input>,
    pub(crate) next: Refresh,
    pub(crate) reply_at: Option<u64>,
    pub(crate) settled_at: u64,
    pub(crate) before: Scene,
    pub(crate) frames: Vec<Frame>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Evidence {
    Model,
    Headless,
    Display,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Workload {
    Idle,
    SustainedOutput,
    Replay,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Link {
    Local,
    Remote {
        direction: Direction,
        added_ms: u16,
        measured_round_trip_ns: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Direction {
    ToHost,
    ToClient,
    Both,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub(crate) struct Input {
    pub(crate) id: u64,
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) pointer: Option<[i32; 2]>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub(crate) struct Refresh {
    pub(crate) sequence: u64,
    pub(crate) at: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Frame {
    pub(crate) at: u64,
    pub(crate) sequence: Option<u64>,
    pub(crate) expected: Scene,
    pub(crate) capture: Capture,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Capture {
    Image {
        input_ids: Vec<u64>,
        observed: Scene,
        presented: Option<Presentation>,
    },
    Held,
    Missing,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Presentation {
    pub(crate) start: u64,
    pub(crate) at: u64,
    pub(crate) refresh: u32,
    pub(crate) sequence: u64,
    pub(crate) flags: u32,
}

#[derive(Debug, Serialize)]
pub(crate) struct Measurements {
    pub(crate) evidence: Evidence,
    pub(crate) first_local_at: Option<u64>,
    pub(crate) first_presented: Option<Presentation>,
    pub(crate) result_at: Option<u64>,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
pub(crate) struct Problem {
    pub(crate) frame: usize,
    pub(crate) issue: Issue,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "reason", rename_all = "snake_case")]
pub(crate) enum Issue {
    Unverified(Gap),
    Failed(Defect),
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Gap {
    Input,
    Refresh,
    Capture,
    Presentation,
    RoundTrip,
    Reply,
    FinalFrame,
    InvalidReference,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Defect {
    Blank,
    Duplicate(String),
    Missing(String),
    Unexpected(String),
    Shifted(String),
    Stale(String),
    Late,
    WrongInput,
    UnexpectedPaint,
}

#[cfg(test)]
mod tests;

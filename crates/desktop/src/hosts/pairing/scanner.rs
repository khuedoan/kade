//! Capture only while the invite field owns the scan task. Frames stay in memory.
use anyhow::{Context as _, Result, bail};

const WIDTH: usize = 640;
const HEIGHT: usize = 480;

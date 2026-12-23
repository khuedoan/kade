//! One timer for the visible list. The window drops it with the sidebar.

use gpui::{App, Context, Task, Window};
use std::time::{Duration, Instant};

pub(super) struct Age {
    pub(super) text: String,
    pub(super) next: Instant,
}

struct Wake {
    deadline: Instant,
    _timer: Task<()>,
}

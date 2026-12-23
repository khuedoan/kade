use super::{Desktop, Status};
use gpui::Context;
use std::time::{Duration, Instant};

const EVENT_BATCH_PAUSE: Duration = Duration::from_millis(1);

impl Desktop {
    pub(crate) fn schedule_undo_expiry(expires_in: Option<Duration>, cx: &Context<Self>) {
        if let Some(delay) = expires_in {
            let timer = cx.background_executor().timer(delay);
            Self::on_ready(cx, timer, |_, (), cx| cx.notify()).detach();
        }
    }
}

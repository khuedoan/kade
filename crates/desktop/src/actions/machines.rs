use super::{Page, Palette};
use crate::actions::ConnectionEntry;
use crate::query::Query;
use kade_client::connection::{ConnectHost, Destination};
use kade_client::pairing::ssh;
use std::mem;
use std::sync::Arc;
use std::time::Instant;

pub(crate) struct Invite {
    pub text: String,
    pub qr: Arc<Vec<Vec<bool>>>,
    pub expires: Instant,
    pub copied_until: Option<Instant>,
}

impl Invite {
    pub(crate) fn preview(&self) -> String {
        if self.text.len() <= 42 {
            return self.text.clone();
        }
        format!(
            "{}…{}",
            &self.text[..10],
            &self.text[self.text.len() - 32..]
        )
    }

    pub(crate) fn status(&self, now: Instant) -> String {
        let remaining = self.expires.saturating_duration_since(now);
        if remaining.is_zero() {
            return "Expired".into();
        }
        let seconds = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
        let prefix = if self.copied_until.is_some_and(|end| now < end) {
            "Copied · "
        } else {
            ""
        };
        format!("{prefix}Expires in {:02}:{:02}", seconds / 60, seconds % 60)
    }
}

#[derive(Default)]
pub(crate) enum HostTask {
    #[default]
    Idle,
    Scanning {
        _task: gpui::Task<()>,
        frame: Option<Arc<gpui::RenderImage>>,
    },
    Connecting {
        _task: gpui::Task<()>,
        question: Option<(Query, async_channel::Sender<String>)>,
    },
}

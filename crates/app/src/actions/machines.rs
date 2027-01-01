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

impl Page {
    pub(crate) fn active_invite(&self) -> Option<&Invite> {
        match self {
            Self::Share {
                invite: Some(invite),
                ..
            } if Instant::now() < invite.expires => Some(invite),
            _ => None,
        }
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

impl Palette {
    pub(crate) const fn connection_input(&self) -> bool {
        matches!(self.page, Page::Connect(_))
    }

    pub(crate) const fn machine_form(&self) -> bool {
        self.connection_input() || self.sharing()
    }

    pub(crate) const fn sharing(&self) -> bool {
        matches!(self.page, Page::Share { .. })
    }

    pub(crate) const fn creating_invite(&self) -> bool {
        matches!(self.page, Page::Share { invite: None, .. }) && self.load.is_some()
    }

    pub(crate) const fn scanning(&self) -> bool {
        matches!(self.host_task, HostTask::Scanning { .. })
    }

    pub(crate) const fn connecting(&self) -> bool {
        matches!(self.host_task, HostTask::Connecting { question: None, .. })
    }

    pub(crate) const fn answering(&self) -> bool {
        matches!(
            self.host_task,
            HostTask::Connecting {
                question: Some(_),
                ..
            }
        )
    }

    pub(crate) const fn can_switch(&self) -> bool {
        !matches!(self.host_task, HostTask::Connecting { .. })
    }

    pub(crate) const fn busy(&self) -> bool {
        !matches!(self.host_task, HostTask::Idle)
    }

    pub(crate) fn connect_request(&self) -> Option<ConnectHost> {
        if self.busy() {
            return None;
        }
        self.destination()
    }

    pub(crate) fn destination(&self) -> Option<ConnectHost> {
        let text = self.query.as_str().trim();
        match self.page {
            Page::Connect(ConnectionEntry::Invite | ConnectionEntry::Address) => {
                text.parse().ok().map(ConnectHost::Address)
            }
            Page::Connect(ConnectionEntry::Ssh) if ssh::destination(text).is_ok() => {
                Some(ConnectHost::Ssh {
                    input: text.to_owned(),
                    label: None,
                    diagnostics: ssh::Diagnostics::Inherit,
                })
            }
            _ => None,
        }
    }

    pub(crate) fn connection_error(&self) -> Option<&'static str> {
        if self.query.is_empty() || self.destination().is_some() {
            return None;
        }
        match self.page {
            Page::Connect(ConnectionEntry::Address) => {
                Some("Check the host public key or private address.")
            }
            Page::Connect(ConnectionEntry::Invite) => {
                Some("Check the host public key or pairing invitation.")
            }
            Page::Connect(ConnectionEntry::Ssh) => Some("Check the SSH destination."),
            _ => None,
        }
    }

    pub(crate) fn masks_input(&self) -> bool {
        self.answering()
            || (self.connection_input()
                && (Destination::sensitive(self.query.as_str())
                    || Destination::sensitive(self.query.display())))
    }

    pub(crate) const fn scan_frame(&self) -> Option<&Arc<gpui::RenderImage>> {
        match &self.host_task {
            HostTask::Scanning { frame, .. } => frame.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn answer_ssh(&mut self) {
        if let HostTask::Connecting { question, .. } = &mut self.host_task
            && let Some((destination, response)) = question.take()
        {
            let reply = mem::replace(&mut self.query, destination);
            drop(response.try_send(reply.as_str().to_owned()));
            self.notice = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::{Edit, Motion};
    use kade_protocol::pairing;

    #[test]
    fn invite_countdown_rounds_up_and_stops_at_expiry() {
        use std::time::Duration;
        let now = Instant::now();
        let mut invite = Invite {
            text: String::new(),
            qr: Arc::default(),
            expires: now + pairing::LIFETIME,
            copied_until: None,
        };
        assert_eq!(invite.status(now), "Expires in 05:00");
        invite.copied_until = Some(now + Duration::from_secs(2));
        assert_eq!(
            invite.status(now + Duration::from_secs(1)),
            "Copied · Expires in 04:59"
        );
        assert_eq!(
            invite.status(now + Duration::from_secs(2)),
            "Expires in 04:58"
        );
        assert_eq!(
            invite.status(now + Duration::from_millis(299_950)),
            "Expires in 00:01"
        );
        assert_eq!(invite.status(invite.expires), "Expired");
        invite.expires = now;
        let mode = Page::Share {
            invite: Some(invite),
            show_qr: true,
        };
        assert!(mode.active_invite().is_none());
    }

    #[test]
    fn a_connection_locks_the_destination_until_failure_or_an_ssh_question() {
        let mut palette = Palette {
            page: Page::Connect(ConnectionEntry::Ssh),
            ..Default::default()
        };
        assert!(palette.connect_request().is_none());
        palette.insert_query_text("atlas");
        assert!(palette.connect_request().is_some());
        palette.host_task = HostTask::Connecting {
            _task: gpui::Task::ready(()),
            question: None,
        };
        assert!(palette.connecting());
        assert!(palette.connect_request().is_none());

        let (tx, _rx) = async_channel::bounded(1);
        palette.host_task = HostTask::Connecting {
            _task: gpui::Task::ready(()),
            question: Some((Query::default(), tx)),
        };
        assert!(!palette.connecting());
        assert!(palette.connect_request().is_none());
        palette.host_task = HostTask::Connecting {
            _task: gpui::Task::ready(()),
            question: None,
        };
        assert!(palette.connecting());
        palette.host_task = HostTask::Idle;
        palette.notice = Some("Host unavailable".into());
        assert!(palette.connect_request().is_some());
        assert!(!palette.connecting());
    }

    #[test]
    fn invitation_paste_trims_the_cli_line_ending_and_rejects_two_lines() {
        let mut palette = Palette {
            page: Page::Connect(ConnectionEntry::Invite),
            ..Default::default()
        };
        assert!(palette.edit_query(Edit::Paste("kadepair1.example\r\n".into())));
        assert_eq!(palette.query.as_str(), "kadepair1.example");
        assert!(palette.masks_input());
        assert!(palette.edit_query(Edit::Paste("one\ntwo".into())));
        assert!(palette.query.is_empty());
        assert_eq!(
            palette.notice.as_deref(),
            Some("Use a single line of text.")
        );
    }

    #[test]
    fn connect_shows_destinations_but_hides_invitations_and_answers() {
        let mut palette = Palette {
            page: Page::Connect(ConnectionEntry::Ssh),
            ..Default::default()
        };
        palette.insert_query_text("demo@Atlas");
        assert!(!palette.masks_input());
        palette.query.select_all();
        palette.insert_query_text("kadepair1.example");
        assert!(palette.masks_input());
        palette.edit_query(Edit::Delete(Motion::Left));
        assert!(palette.query.is_empty());
        palette.insert_query_text("atlas");
        let (tx, _rx) = async_channel::bounded(1);
        palette.host_task = HostTask::Connecting {
            _task: gpui::Task::ready(()),
            question: Some((Query::default(), tx)),
        };
        palette.notice = Some("Password".into());
        assert!(palette.masks_input());
        assert!(!palette.insert_query_text("invalid\nanswer"));
        palette.edit_query(Edit::Delete(Motion::Left));
        assert_eq!(palette.notice.as_deref(), Some("Password"));
    }
}

use kade_client::Error;
use kade_client::connection::PathKind;
use kade_protocol::BootId;
use kade_protocol::api::error::WorkspaceError;
use std::collections::VecDeque;
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::SystemTime;

const LIMIT: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Route {
    Local,
    Direct,
    Relayed,
    RemoteUnknown,
}

impl Route {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Local => "Local socket",
            Self::Direct => "Direct",
            Self::Relayed => "Relayed",
            Self::RemoteUnknown => "Remote, path unknown",
        }
    }
}

impl From<Option<PathKind>> for Route {
    fn from(path: Option<PathKind>) -> Self {
        match path {
            Some(PathKind::Direct) => Self::Direct,
            Some(PathKind::Relay) => Self::Relayed,
            None => Self::RemoteUnknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    Denied,
    Incompatible,
    Restarted,
    TimedOut,
    Unreachable,
    InvalidReply,
    Rejected,
    Other,
}

impl Failure {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Denied => "Access denied",
            Self::Incompatible => "Incompatible protocol",
            Self::Restarted => "Host restarted",
            Self::TimedOut => "Connection timed out",
            Self::Unreachable => "Connection unavailable",
            Self::InvalidReply => "Invalid or incomplete reply",
            Self::Rejected => "Host rejected the request",
            Self::Other => "Connection error",
        }
    }
}

impl From<&Error> for Failure {
    fn from(error: &Error) -> Self {
        match error {
            Error::Denied => Self::Denied,
            Error::Discovery(cause) | Error::Workspace(cause) => match cause {
                WorkspaceError::Incompatible(_) => Self::Incompatible,
                WorkspaceError::Restarted => Self::Restarted,
                WorkspaceError::Io(cause) => Self::from(cause.kind()),
                WorkspaceError::Rejected(_) => Self::Rejected,
                _ => Self::InvalidReply,
            },
            Error::Rejected(rejection) if rejection.code == kade_protocol::ErrorCode::Restarted => {
                Self::Restarted
            }
            Error::Rejected(_) => Self::Rejected,
            Error::Socket(_, cause) | Error::Io(cause) => Self::from(cause.kind()),
            Error::Timeout(..) => Self::TimedOut,
            Error::ResponseLimit | Error::UnexpectedReply | Error::Json(_) => Self::InvalidReply,
            error if error.disconnected() => Self::Unreachable,
            _ => Self::Other,
        }
    }
}

impl From<ErrorKind> for Failure {
    fn from(kind: ErrorKind) -> Self {
        match kind {
            ErrorKind::TimedOut | ErrorKind::WouldBlock => Self::TimedOut,
            ErrorKind::PermissionDenied => Self::Denied,
            ErrorKind::InvalidData => Self::InvalidReply,
            _ => Self::Unreachable,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Transition {
    Connecting,
    Connected(Route),
    Reconnected(Route),
    Restarted(Route),
    PathChanged(Route),
    Disconnected(Option<Failure>),
    AttemptFailed(Option<Failure>),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) at: SystemTime,
    change: Transition,
}

impl Entry {
    pub(super) fn labels(&self) -> (&'static str, &'static str) {
        match self.change {
            Transition::Connecting => ("Connecting", ""),
            Transition::Connected(route) => ("Connected", route.label()),
            Transition::Reconnected(route) => ("Reconnected", route.label()),
            Transition::Restarted(route) => ("Connected after host restart", route.label()),
            Transition::PathChanged(route) => ("Path changed", route.label()),
            Transition::Disconnected(reason) => ("Disconnected", reason.map_or("", Failure::label)),
            Transition::AttemptFailed(reason) => (
                "Connection attempt failed",
                reason.map_or("", Failure::label),
            ),
        }
    }
}

#[derive(Default)]
pub(crate) struct History {
    entries: Arc<VecDeque<Entry>>,
    last_boot: Option<BootId>,
    route: Option<Route>,
}

impl History {
    pub(crate) fn connecting(&mut self) {
        self.push(Transition::Connecting);
    }

    pub(crate) fn connected(&mut self, boot: BootId, route: Route) {
        self.route = Some(route);
        let change = match self.last_boot.replace(boot) {
            None => Transition::Connected(route),
            Some(previous) if previous == boot => Transition::Reconnected(route),
            Some(_) => Transition::Restarted(route),
        };
        self.push(change);
    }

    pub(crate) fn disconnected(&mut self, failure: Option<&Error>) {
        let reason = failure.map(Failure::from);
        if self.route.take().is_some() {
            self.push(Transition::Disconnected(reason));
        } else {
            self.push(Transition::AttemptFailed(reason));
        }
    }

    /// The first path sample can repeat the path recorded at catalog admission.
    pub(crate) fn path_changed(&mut self, route: Route) -> bool {
        if self.route.is_none_or(|current| current == route) {
            return false;
        }

        self.route = Some(route);
        self.push(Transition::PathChanged(route));
        true
    }

    pub(super) fn entries(&self) -> Arc<VecDeque<Entry>> {
        Arc::clone(&self.entries)
    }

    fn push(&mut self, change: Transition) {
        let entries = Arc::make_mut(&mut self.entries);
        if entries.len() == LIMIT {
            entries.pop_front();
        }
        entries.push_back(Entry {
            at: SystemTime::now(),
            change,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{BootId, Error, ErrorKind, History, LIMIT, Route};
    use std::num::NonZeroU128;

    #[test]
    fn retains_only_actual_changes_and_bounds_history() {
        let mut history = History::default();
        let boot = BootId(NonZeroU128::MIN);
        history.connecting();
        history.connected(boot, Route::Relayed);

        assert!(
            !history.path_changed(Route::Relayed),
            "Initial route is already recorded"
        );
        assert!(
            history.path_changed(Route::Direct),
            "Record a change to direct"
        );
        history.disconnected(Some(&Error::Io(ErrorKind::TimedOut.into())));
        assert!(
            !history.path_changed(Route::Relayed),
            "Ignore an update after disconnect"
        );
        history.connecting();
        history.connected(boot, Route::Direct);

        let entries = history.entries();
        let labels: Vec<_> = entries.iter().map(super::Entry::labels).collect();
        assert_eq!(
            labels,
            [
                ("Connecting", ""),
                ("Connected", "Relayed"),
                ("Path changed", "Direct"),
                ("Disconnected", "Connection timed out"),
                ("Connecting", ""),
                ("Reconnected", "Direct"),
            ],
            "Record transitions in order"
        );

        for _ in 0..LIMIT {
            history.connecting();
            history.disconnected(None);
        }
        let entries = history.entries();
        assert_eq!(entries.len(), LIMIT, "Keep only the most recent changes");
        assert!(
            entries.iter().all(|entry| entry.labels().1.is_empty()),
            "Evict the oldest entries"
        );
    }
}

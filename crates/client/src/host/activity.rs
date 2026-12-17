//! One clock for program state in every view of a host.
use crate::session::SessionMetadata;
use crate::workspace::distinguish_titles;
use kade_protocol::ProcessRef;
use kade_protocol::api::activity::{PaneActivity, TerminalMetadata};
use kade_protocol::api::catalog::Catalog;
use kade_protocol::terminal::{Activity, display_title};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

/// Availability of the activity stream on the current catalog connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActivityFeed {
    /// Awaiting the first complete report.
    #[default]
    Waiting,
    /// A complete report is available, possibly empty.
    Live,
    /// The stream failed before the next report.
    Unavailable,
}

/// Program reports in server order. Program numbers depend on that order.
#[derive(Clone, Default)]
pub struct HostActivity {
    feed: ActivityFeed,
    rows: Arc<[Observation]>,
    by_name: Arc<HashMap<String, usize>>,
    metadata: Arc<SessionMetadata>,
}

/// Borrow display fields for a single process without attaching to its screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalPresentation<'a> {
    /// The program report name, or the verified foreground executable.
    pub program: Option<&'a str>,
    /// Automatic terminal label, before a user-defined title is applied.
    pub title: Option<&'a str>,
    /// Directory for display only. The host resolves the working directory on launch.
    pub directory: Option<&'a str>,
    /// The program's status, or standalone terminal progress.
    pub activity: Option<(Activity, &'a str)>,
}

impl<'a> TerminalPresentation<'a> {
    /// Use a live title, a program name, or the final directory component.
    #[must_use]
    pub fn automatic_title(&self) -> Option<&'a str> {
        self.title.or(self.program).or_else(|| {
            let path = self.directory?;
            Some(
                path.rsplit('/')
                    .find(|part| !part.is_empty())
                    .unwrap_or(path),
            )
        })
    }
}

/// A program and the last change seen on this connection.
#[derive(Clone)]
pub struct Observation {
    current: bool,
    /// The most recent complete report.
    pub row: PaneActivity,
    /// Distinct program title among current reports on this host.
    pub heading: String,
    /// The first report is a baseline. Only later changes have a local time.
    pub changed: Option<Instant>,
}

impl HostActivity {
    /// Return the state of the feed.
    #[must_use]
    pub const fn feed(&self) -> ActivityFeed {
        self.feed
    }

    pub(super) fn reconcile(self: &mut Arc<Self>, catalog: &Catalog) {
        let current =
            |entry: &Observation| catalog.process(&entry.row.pane) == Some(entry.row.address);
        if self
            .rows
            .iter()
            .all(|entry| entry.current == current(entry))
        {
            return;
        }
        let rows = Arc::make_mut(&mut Arc::make_mut(self).rows);
        for entry in &mut *rows {
            entry.current = current(entry);
        }
        distinguish(rows);
    }

    /// Only the exact generation can supply the visible title or directory.
    #[must_use]
    pub fn metadata(&self, process: ProcessRef) -> Option<&TerminalMetadata> {
        Some(&self.metadata.get(&process)?.terminal)
    }

    /// Join both feeds only for the requested process, including after a restart or rename.
    #[must_use]
    pub fn presentation(&self, name: &str, process: ProcessRef) -> TerminalPresentation<'_> {
        let report = self.get(name).filter(|row| row.address == process);
        let display = self.metadata.get(&process);
        let metadata = display.map(|entry| &entry.terminal);
        let program = report
            .and_then(|row| row.program_name.as_deref())
            .or_else(|| metadata?.program.as_deref());
        TerminalPresentation {
            program: program.or_else(|| Some(metadata?.foreground.as_ref()?.name.as_str())),
            title: program.or_else(|| metadata?.title.as_deref()),
            directory: metadata.and_then(|row| row.directory.as_deref()),
            activity: report
                .map(|row| (row.activity, row.summary.as_str()))
                .or_else(|| {
                    let (state, detail) = display?.progress.as_ref()?;
                    Some((*state, detail.as_str()))
                }),
        }
    }

    pub(super) fn publish_metadata(self: &mut Arc<Self>, metadata: SessionMetadata) {
        if metadata.len() != self.metadata.len()
            || metadata.iter().any(|(id, next)| {
                !self
                    .metadata
                    .get(id)
                    .is_some_and(|old| Arc::ptr_eq(old, next))
            })
        {
            Arc::make_mut(self).metadata = Arc::new(metadata);
        }
    }

    /// Read a program by its terminal name in the current catalog.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&PaneActivity> {
        Some(&self.observation(name).filter(|entry| entry.current)?.row)
    }

    /// Iterate in host order.
    pub fn reports(&self) -> impl Iterator<Item = &Observation> {
        self.rows.iter().filter(|entry| entry.current)
    }

    pub(super) fn unavailable() -> Self {
        Self {
            feed: ActivityFeed::Unavailable,
            ..Self::default()
        }
    }

    /// Retain the age of unchanged reports and only expose current processes.
    #[must_use]
    pub fn report(&self, catalog: &Catalog, rows: Vec<PaneActivity>, now: Instant) -> Arc<Self> {
        let mut activity = Arc::new(self.updated(rows, now));
        activity.reconcile(catalog);
        activity
    }

    fn updated(&self, rows: Vec<PaneActivity>, now: Instant) -> Self {
        let mut by_name = HashMap::with_capacity(rows.len());
        let mut rows = rows
            .into_iter()
            .enumerate()
            .map(|(index, mut row)| {
                row.program = row.program.as_deref().and_then(display_title);
                by_name.insert(row.pane.clone(), index);
                Observation {
                    current: true,
                    heading: String::new(),
                    changed: self.observed_change(&row, now),
                    row,
                }
            })
            .collect::<Arc<[_]>>();
        distinguish(Arc::make_mut(&mut rows));
        Self {
            feed: ActivityFeed::Live,
            rows,
            by_name: Arc::new(by_name),
            metadata: Arc::clone(&self.metadata),
        }
    }

    fn observation(&self, name: &str) -> Option<&Observation> {
        self.rows.get(*self.by_name.get(name)?)
    }

    fn observed_change(&self, row: &PaneActivity, now: Instant) -> Option<Instant> {
        if self.feed != ActivityFeed::Live {
            return None;
        }

        if let Some(prior) = self.observation(&row.pane)
            && prior.row.address == row.address
            && prior.row.activity == row.activity
            && prior.row.program == row.program
            && prior.row.summary == row.summary
        {
            return prior.changed;
        }

        Some(now)
    }
}

fn distinguish(rows: &mut [Observation]) {
    let headings = distinguish_titles(rows.iter().filter(|entry| entry.current).map(|entry| {
        let pane = entry.row.title.as_str();
        (entry.row.program.as_deref().unwrap_or(pane), Some(pane))
    }))
    .into_iter()
    .map(std::borrow::Cow::into_owned)
    .collect::<Vec<_>>();
    for (entry, heading) in rows.iter_mut().filter(|entry| entry.current).zip(headings) {
        entry.heading = heading;
    }
}

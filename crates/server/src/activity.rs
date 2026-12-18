use crate::Server;
use kade_protocol::api::activity::{
    HostNotice, MetadataSnapshot, MetadataVersion, PaneActivity, TerminalMetadata,
};
use kade_protocol::api::window::MAX_HOSTED_TERMINALS;
use kade_protocol::terminal;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Changes {
    revision: u64,
    notices: VecDeque<(u64, Arc<HostNotice>)>,
    next_sample: Option<Instant>,
}

pub(super) struct ActivityReport {
    revision: u64,
    pub(super) programs: Vec<PaneActivity>,
    pub(super) metadata: MetadataSnapshot,
}

#[derive(Default)]
pub(super) struct ActivityChange {
    changes: Mutex<Changes>,
    changed: Condvar,
    report: Mutex<Option<Arc<ActivityReport>>>,
}

impl ActivityChange {
    fn begin_sample(&self, now: Instant, interval: Duration) -> bool {
        let mut changes = self.changes.lock().expect("activity revision mutex");
        if changes.next_sample.is_some_and(|deadline| now < deadline) {
            return false;
        }
        changes.next_sample = Some(now + interval);
        true
    }

    pub(super) fn notify(&self) {
        self.changes
            .lock()
            .expect("activity revision mutex")
            .revision += 1;
        self.changed.notify_all();
    }

    pub(super) fn notice(&self, event: HostNotice) {
        let mut changes = self.changes.lock().expect("activity revision mutex");
        changes.revision += 1;
        let revision = changes.revision;
        changes
            .notices
            .retain(|(_, old)| old.address != event.address);
        if changes.notices.len() == MAX_HOSTED_TERMINALS {
            changes.notices.pop_front();
        }
        changes.notices.push_back((revision, Arc::new(event)));
        drop(changes);
        self.changed.notify_all();
    }

    pub(super) fn wait(
        &self,
        previous: Option<u64>,
        timeout: Duration,
    ) -> (u64, Vec<Arc<HostNotice>>) {
        let (changes, _) = self
            .changed
            .wait_timeout_while(
                self.changes.lock().expect("activity revision mutex"),
                timeout,
                |state| previous == Some(state.revision),
            )
            .expect("activity revision mutex");
        let notices = changes
            .notices
            .iter()
            .rev()
            .take_while(|(revision, _)| previous.is_some_and(|seen| seen < *revision))
            .map(|(_, event)| Arc::clone(event))
            .collect();
        let revision = changes.revision;
        drop(changes);
        (revision, notices)
    }
}

impl Server {
    pub(super) fn refresh_metadata(&self, interval: Duration) {
        if !self.activity_change.begin_sample(Instant::now(), interval) {
            return;
        }
        let state = self.sessions.read();
        let terminals: Vec<_> = state
            .blocks
            .listed()
            .map(|entry| Arc::clone(&entry.value))
            .collect();
        drop(state);
        let mut changed = false;
        for terminal in terminals {
            changed |= terminal.sample();
        }
        if changed {
            self.activity_change.notify();
        }
    }

    pub(super) fn activity(&self, revision: u64) -> Arc<ActivityReport> {
        let mut latest = self.activity_change.report.lock().expect("activity report");
        if let Some(report) = latest.as_ref()
            && report.revision >= revision
        {
            return Arc::clone(report);
        }

        let (programs, terminals) = self.activity_rows();
        let version = latest
            .as_ref()
            .filter(|last| last.metadata.terminals == terminals)
            .map_or(
                MetadataVersion {
                    epoch: self.epoch,
                    revision,
                },
                |last| last.metadata.version,
            );
        let report = Arc::new(ActivityReport {
            revision,
            programs,
            metadata: MetadataSnapshot { version, terminals },
        });
        *latest = Some(Arc::clone(&report));
        report
    }

    fn activity_rows(&self) -> (Vec<PaneActivity>, Vec<TerminalMetadata>) {
        let mut metadata = Vec::new();
        let state = self.sessions.read();
        let order: Vec<_> = state
            .directory
            .catalog_windows()
            .flat_map(|entry| entry.layout.blocks.iter().copied())
            .collect();
        let mut rows: Vec<_> = state
            .blocks
            .listed()
            .enumerate()
            .filter_map(|(index, pane)| {
                let address = pane.binding.process;
                let terminal = &pane.value;
                let (program, display) = terminal.presentation(address, self.name.as_deref());
                metadata.push(display);
                let status = program?;
                let tab = state
                    .directory
                    .windows()
                    .find(|entry| entry.layout.blocks.contains(&address.block));
                let index = tab
                    .and_then(|entry| {
                        entry
                            .layout
                            .blocks
                            .iter()
                            .position(|id| id == &address.block)
                    })
                    .unwrap_or(index);

                let session_id = pane.scope.id();
                Some(PaneActivity {
                    session: session_id
                        .and_then(|id| state.directory.session(id))
                        .map(|s| s.view().name.clone()),
                    session_id,
                    pane: pane.binding.name.clone(),
                    address,
                    tab: tab.map(|entry| entry.layout.name.clone()),
                    title: pane.label.clone().unwrap_or_else(|| {
                        terminal::pane_display_name(&pane.binding.name, Some(index)).into_owned()
                    }),
                    program: status.heading().map(str::to_owned),
                    program_name: status.program_name(),
                    activity: status.activity(),
                    summary: status.activity_detail(),
                })
            })
            .collect();
        drop(state);

        rows.sort_by_key(|row| {
            order
                .iter()
                .position(|block| *block == row.address.block)
                .unwrap_or(order.len())
        });
        (rows, metadata)
    }
}

#[cfg(test)]
#[test]
fn live_notices_coalesce_per_pane_and_survive_a_later_status_change() {
    use kade_protocol::terminal::{Address, TerminalNotice};
    let feed = ActivityChange::default();
    let (before, _) = feed.wait(None, Duration::ZERO);
    let notice = |id, text| HostNotice {
        pane: format!("build-{id}"),
        address: Address::decode(&[id; 48]).unwrap(),
        notice: TerminalNotice::from_text("", text).unwrap(),
    };
    feed.notice(notice(1, "one"));
    feed.notice(notice(1, "two"));
    feed.notice(notice(2, "three"));
    feed.notify();
    let (after, latest) = feed.wait(Some(before), Duration::ZERO);
    assert_eq!(
        latest,
        [Arc::new(notice(2, "three")), Arc::new(notice(1, "two"))]
    );
    assert_eq!(feed.wait(None, Duration::ZERO), (after, Vec::new()));
    feed.notify();
    assert_eq!(feed.wait(Some(after), Duration::ZERO).1, Vec::new());
}

#[cfg(test)]
#[test]
fn subscribers_share_one_process_sample_per_heartbeat() {
    let feed = ActivityChange::default();
    let now = Instant::now();
    let interval = Duration::from_secs(2);
    assert!(feed.begin_sample(now, interval));
    for _ in 0..8 {
        feed.notify();
        assert!(!feed.begin_sample(now, interval));
    }
    assert!(feed.begin_sample(now + interval, interval));
}

//! Own the activity picker rows, their order, and the context shown in tooltips.

use super::{ActivityFeed, HostActivity};
use crate::actions;
use crate::actions::{Command, PaletteItems, PaneTarget};
use crate::hosts::HostViewId;
use anyhow::Result;
use kade_client::workspace::distinguish_titles;
use kade_config::{ActivityGroup, activity};
use kade_protocol::api::activity::PaneActivity;
use kade_protocol::terminal::Activity;
use kade_protocol::{ProcessRef, SessionId, terminal};
use std::cmp::Reverse;
use std::sync::{Arc, Weak};

#[derive(Default)]
pub(crate) struct ActivityPanel {
    grouping: ActivityGroup,
    sources: Vec<Source>,
    pub(super) project: Option<SessionId>,
}

pub(super) struct Source {
    host: HostViewId,
    label: String,
    state: State,
    last: Weak<HostActivity>,
}

enum State {
    Pending,
    Ready(Vec<Row>),
    Unavailable,
}

struct Row {
    address: ProcessRef,
    session: Option<String>,
    activity: Activity,
    title: String,
    detail: String,
    caption: Option<String>,
}

pub(crate) struct Report<'activity> {
    pub(crate) title: &'activity str,
    pub(crate) summary: &'activity str,
    pub(crate) location: String,
}

impl ActivityPanel {
    pub(super) fn replace_sources(&mut self, sources: Vec<Source>) {
        self.sources = sources;
    }

    pub(super) fn follow(&mut self, host: HostViewId, activity: &Arc<HostActivity>) {
        let Some(source) = self.sources.iter_mut().find(|source| source.host == host) else {
            return;
        };
        if source.last.ptr_eq(&Arc::downgrade(activity)) {
            return;
        }
        source.last = Arc::downgrade(activity);
        let result = match activity.feed() {
            ActivityFeed::Waiting => {
                source.state = State::Pending;
                return;
            }
            ActivityFeed::Unavailable => {
                source.state = State::Unavailable;
                return;
            }
            ActivityFeed::Live => Ok(activity.reports().map(|entry| entry.row.clone()).collect()),
        };
        self.update(host, result);
    }

    fn update(&mut self, host: HostViewId, result: Result<Vec<PaneActivity>>) {
        let hosts = self.sources.len();
        let Some(source) = self.sources.iter_mut().find(|source| source.host == host) else {
            return;
        };

        source.state = result.map_or(State::Unavailable, |mut rows| {
            if let Some(project) = &self.project {
                rows.retain(|row| row.session_id.as_ref() == Some(project));
            }
            State::Ready(prepare_rows(rows))
        });
        source.refresh_labels(self.grouping, hosts);
    }

    pub(crate) fn group_by(&mut self, grouping: ActivityGroup) {
        if self.grouping == grouping {
            return;
        }

        self.grouping = grouping;
        let hosts = self.sources.len();

        for source in &mut self.sources {
            source.refresh_labels(grouping, hosts);
        }
    }

    pub(crate) fn report(&self, host: HostViewId, address: ProcessRef) -> Option<Report<'_>> {
        let source = self.sources.iter().find(|source| source.host == host)?;
        let row = source.rows().iter().find(|row| row.address == address)?;

        let host = (self.sources.len() == 1).then_some(source.label.as_str());
        let session = match self.grouping {
            ActivityGroup::Priority => row.session.as_deref(),
            ActivityGroup::Session => None,
        };
        let location = match (host, session) {
            (Some(host), Some(session)) => format!("{host} · {session}"),
            (Some(label), None) | (None, Some(label)) => label.to_owned(),
            (None, None) => String::new(),
        };

        Some(Report {
            title: &row.title,
            summary: row.summary(),
            location,
        })
    }

    pub(crate) fn items(&self, query: &str) -> PaletteItems<'_> {
        let mut rows = self
            .sources
            .iter()
            .flat_map(|source| source.rows().iter().map(move |row| (source.host, row)))
            .filter(|(_, row)| {
                let state = activity::state_name(row.activity);
                actions::matches_query(query, [&row.title, row.summary(), state])
            })
            .collect::<Vec<_>>();

        match self.grouping {
            ActivityGroup::Session => rows.sort_by(|(a, left), (b, right)| {
                a.cmp(b)
                    .then_with(|| left.session.cmp(&right.session))
                    .then_with(|| right.activity.cmp(&left.activity))
            }),
            ActivityGroup::Priority => rows.sort_by_key(|(_, row)| Reverse(row.activity)),
        }

        rows.into_iter()
            .map(|(host, row)| {
                (
                    Command::FocusPane(PaneTarget::Activity {
                        host,
                        address: row.address,
                    }),
                    row.title.as_str(),
                    row.summary(),
                )
            })
            .collect()
    }

    pub(crate) fn empty_notice(&self) -> Option<String> {
        if self
            .sources
            .iter()
            .any(|source| matches!(source.state, State::Pending))
        {
            return Some("Loading activity…".into());
        }

        self.unavailable_notice()
    }

    pub(crate) fn unavailable_notice(&self) -> Option<String> {
        let count = self
            .sources
            .iter()
            .filter(|source| matches!(source.state, State::Unavailable))
            .count();

        match count {
            0 => None,
            1 => Some("1 host unavailable".into()),
            _ => Some(format!("{count} hosts unavailable")),
        }
    }
}

impl Source {
    pub(super) const fn pending(host: HostViewId, label: String) -> Self {
        Self {
            host,
            label,
            last: Weak::new(),
            state: State::Pending,
        }
    }

    fn rows(&self) -> &[Row] {
        match &self.state {
            State::Ready(rows) => rows,
            State::Pending | State::Unavailable => &[],
        }
    }

    fn refresh_labels(&mut self, grouping: ActivityGroup, hosts: usize) {
        let State::Ready(rows) = &mut self.state else {
            return;
        };

        let host = (hosts > 1).then_some(self.label.as_str());

        for row in rows {
            let detail = &row.detail;
            let session = row.session.as_deref().unwrap_or("No session");
            row.caption = match (host, grouping) {
                (None, ActivityGroup::Priority) => None,
                (None, ActivityGroup::Session) => Some(format!("{session} · {detail}")),
                (Some(host), ActivityGroup::Priority) => Some(format!("{host} · {detail}")),
                (Some(host), ActivityGroup::Session) => {
                    Some(format!("{host} · {session} · {detail}"))
                }
            };
        }
    }
}

fn prepare_rows(mut reports: Vec<PaneActivity>) -> Vec<Row> {
    for report in &mut reports {
        report.program = report.program.as_deref().and_then(terminal::display_title);
    }

    let headings = distinguish_titles(reports.iter().map(|report| {
        let pane = report.title.as_str();
        (report.program.as_deref().unwrap_or(pane), Some(pane))
    }))
    .into_iter()
    .map(std::borrow::Cow::into_owned)
    .collect::<Vec<_>>();

    reports
        .into_iter()
        .zip(headings)
        .map(|(report, heading)| Row::new(report, heading))
        .collect()
}

impl Row {
    fn new(report: PaneActivity, mut heading: String) -> Self {
        let mut detail = report.summary;

        if report.program.as_ref() == Some(&heading) && report.title != heading {
            detail = format!("{} · {detail}", report.title);
        }

        if let Some(tab) = report.tab.filter(|tab| {
            !tab.eq_ignore_ascii_case(&report.title) && report.program.as_ref() != Some(tab)
        }) {
            if report.program.is_none() {
                heading = format!("{tab} · {heading}");
            } else {
                detail = format!("{tab} · {detail}");
            }
        }

        Self {
            address: report.address,
            session: report.session,
            activity: report.activity,
            title: heading,
            detail,
            caption: None,
        }
    }

    fn summary(&self) -> &str {
        self.caption.as_deref().unwrap_or(&self.detail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::test_session;

    use crate::session::scene_process as process;

    #[test]
    fn project_activity_excludes_other_sessions_on_the_same_host() {
        let host = HostViewId::fixture(1);
        let mut panel = ActivityPanel {
            project: Some(test_session("original")),
            ..ActivityPanel::default()
        };
        panel.replace_sources(vec![Source::pending(host, "Local".into())]);
        let report = |name: &str, id: &str| PaneActivity {
            address: process(name),
            session_id: Some(test_session(id)),
            pane: format!("shell-{name}"),
            tab: None,
            title: name.into(),
            program: None,
            program_name: None,
            session: Some(name.into()),
            activity: Activity::Working,
            summary: "Working".into(),
        };
        panel.update(
            host,
            Ok(vec![
                report("Renamed", "original"),
                report("Build", "replacement"),
            ]),
        );
        let rows = panel.items("");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, "Renamed");
    }

    #[test]
    fn selection_does_not_follow_a_reused_pane_name() {
        use crate::actions::{Page, Palette};

        let host = HostViewId::fixture(1);
        let mut panel = ActivityPanel::default();
        panel.replace_sources(vec![Source::pending(host, "Atlas".into())]);
        let mut picker = Palette::new(Page::Activity);
        let mut job = task("Build", None, Activity::Working);
        panel.update(host, Ok(vec![job.clone()]));
        picker.select(0, Some(panel.items("")[0].0.clone()));

        job.summary = "Building 50%".into();
        panel.update(host, Ok(vec![job.clone()]));
        assert_eq!(picker.selected_row(&panel.items("")), Some(0));

        job.address = process("replacement");
        panel.update(host, Ok(vec![job]));
        assert_eq!(picker.selected_row(&panel.items("")), None);
    }

    #[test]
    fn blank_program_titles_keep_the_pane_label() {
        let host = HostViewId::fixture(1);
        let mut panel = ActivityPanel::default();
        panel.replace_sources(vec![Source::pending(host, "Local".into())]);

        let row = PaneActivity {
            address: process("shell-1"),
            session_id: None,
            pane: "shell-1".into(),
            tab: Some("Build".into()),
            title: "build".into(),
            program: Some("  ".into()),
            program_name: None,
            session: None,
            activity: Activity::Working,
            summary: "Working".into(),
        };

        panel.update(host, Ok(vec![row]));
        let rows = panel.items("build");
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].1, rows[0].2), ("build", "Working"));
    }

    #[test]
    fn duplicate_names_keep_their_numbers_when_rank_or_filter_changes() {
        let host = HostViewId::fixture(1);
        let mut panel = ActivityPanel::default();
        panel.replace_sources(vec![Source::pending(host, "Atlas".into())]);

        let report = |id: &str, state| PaneActivity {
            address: process(id),
            session_id: None,
            pane: id.into(),
            tab: Some("Release".into()),
            title: "West".into(),
            program: Some("Deploy".into()),
            program_name: None,
            session: None,
            activity: state,
            summary: activity::state_name(state).into(),
        };

        panel.update(
            host,
            Ok(vec![
                report("alpha", Activity::Working),
                report("beta", Activity::Blocked),
            ]),
        );

        let top = panel.items("");
        assert_eq!(top[0].1, "2 · West · Deploy");
        assert_eq!(
            top[0].2,
            format!("Release · {}", activity::state_name(Activity::Blocked))
        );

        panel.update(
            host,
            Ok(vec![
                report("alpha", Activity::Blocked),
                report("beta", Activity::Done),
            ]),
        );

        let rows = panel.items("deploy 2");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].1, "2 · West · Deploy");
        assert!(
            matches!(&rows[0].0, Command::FocusPane(PaneTarget::Activity {host: id, address}) if *id == host && *address == process("beta"))
        );
        assert_eq!(panel.items("")[0].1, "1 · West · Deploy");

        let report = panel.report(host, process("beta")).expect("second report");
        assert_eq!(report.title, "2 · West · Deploy");
        assert_eq!(report.summary, "Release · done");
        assert_eq!(report.location, "Atlas");

        panel.update(host, Ok(vec![]));
        assert!(panel.report(host, process("beta")).is_none());
    }

    #[test]
    fn an_idle_local_shell_does_not_hide_an_unavailable_host() {
        let mut panel = ActivityPanel::default();
        let local = HostViewId::fixture(1);
        let remote = HostViewId::fixture(2);
        panel.replace_sources(vec![
            Source::pending(local, "Local".into()),
            Source::pending(remote, "Remote".into()),
        ]);

        panel.update(local, Ok(Vec::new()));
        assert_eq!(panel.empty_notice().as_deref(), Some("Loading activity…"));

        panel.update(remote, Err(anyhow::anyhow!("Disconnected")));
        assert_eq!(panel.empty_notice().as_deref(), Some("1 host unavailable"));

        panel.update(remote, Ok(Vec::new()));
        assert_eq!(panel.empty_notice(), None);
    }

    #[test]
    fn grouping_changes_refresh_labels_search_and_tooltips_without_a_host_reply() {
        let host = HostViewId::fixture(1);
        let mut panel = ActivityPanel::default();
        panel.replace_sources(vec![Source::pending(host, "Atlas".into())]);
        panel.update(
            host,
            Ok(vec![task("Build", Some("West"), Activity::Working)]),
        );

        let report = panel
            .report(host, process("Build"))
            .expect("original report");
        assert_eq!(report.location, "Atlas · West");
        assert_eq!(panel.items("")[0].2, report.summary);

        for (group, summary, location) in [
            (ActivityGroup::Session, "West · working", "Atlas"),
            (ActivityGroup::Priority, "working", "Atlas · West"),
        ] {
            panel.group_by(group);
            panel.group_by(group);

            let report = panel
                .report(host, process("Build"))
                .expect("grouped report");
            assert_eq!(report.location, location);
            assert_eq!(report.summary, summary);
            assert_eq!(panel.items("")[0].2, summary);
            assert_eq!(
                !panel.items("west").is_empty(),
                group == ActivityGroup::Session
            );
        }
    }

    #[test]
    fn grouping_orders_hosts_then_sessions_and_does_not_duplicate_context() {
        let local = HostViewId::fixture(1);
        let remote = HostViewId::fixture(2);
        let mut panel = ActivityPanel::default();
        panel.replace_sources(vec![
            Source::pending(remote, "Atlas".into()),
            Source::pending(local, "Local".into()),
        ]);
        panel.group_by(ActivityGroup::Session);

        panel.update(
            remote,
            Ok(vec![task("Run", Some("East"), Activity::Blocked)]),
        );
        panel.update(
            local,
            Ok(vec![
                task("Build", Some("West"), Activity::Working),
                task("Review", Some("East"), Activity::Done),
                task("Plan", None, Activity::Done),
            ]),
        );

        assert_eq!(titles(&panel), ["Plan", "Review", "Build", "Run"]);

        let report = panel
            .report(local, process("Plan"))
            .expect("unassigned task");
        assert_eq!(report.location, "");
        assert_eq!(report.summary, "Local · No session · done");
        assert_eq!(panel.items("no session").len(), 1);

        panel.group_by(ActivityGroup::Priority);
        assert_eq!(titles(&panel), ["Run", "Build", "Review", "Plan"]);

        let report = panel.report(remote, process("Run")).expect("priority task");
        assert_eq!(report.location, "East");
        assert_eq!(report.summary, "Atlas · blocked");

        panel.update(remote, Err(anyhow::anyhow!("Offline")));
        panel.group_by(ActivityGroup::Session);
        assert_eq!(titles(&panel), ["Plan", "Review", "Build"]);
        assert!(panel.report(remote, process("Run")).is_none());
        assert_eq!(
            panel.unavailable_notice().as_deref(),
            Some("1 host unavailable")
        );
    }

    fn titles(panel: &ActivityPanel) -> Vec<&str> {
        panel
            .items("")
            .into_iter()
            .map(|(_, label, _)| label)
            .collect()
    }

    fn task(title: &str, session: Option<&str>, activity: Activity) -> PaneActivity {
        PaneActivity {
            address: process(title),
            session_id: None,
            pane: format!("pane-{title}"),
            title: title.into(),
            tab: None,
            program: None,
            program_name: None,
            session: session.map(str::to_owned),
            activity,
            summary: activity::state_name(activity).into(),
        }
    }
}

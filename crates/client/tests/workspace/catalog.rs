use super::{TAB, revision};
use kade_client::host::{Host, HostSnapshot};
use kade_client::session::structure::Rejection;
use kade_client::workspace::{SessionSave, Workspace};
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::session::SessionView;
use kade_protocol::{SessionId, WindowId};
use std::num::NonZeroU128;
use std::sync::Arc;
use std::time::Instant;

const BUILD: SessionId = SessionId(NonZeroU128::MIN);
const CLOSED: SessionId = SessionId(NonZeroU128::new(2).unwrap());
const TEST: SessionId = SessionId(NonZeroU128::MAX);

fn grouped(epoch: &str, version: u64, group: Option<SessionId>) -> Arc<HostSnapshot> {
    let base = revision(epoch, version, 50);
    let mut catalog = base.catalog.clone();
    catalog.sessions = [(BUILD, "Build"), (TEST, "Test")]
        .map(|(id, name)| SessionView {
            id,
            name: name.to_owned(),
        })
        .into();
    for pane in &mut catalog.terminals {
        pane.session = group;
    }
    let mut tabs = base.windows.clone();
    tabs[0].session = group;
    Arc::new(
        WorkspaceSnapshot {
            catalog,
            windows: tabs,
        }
        .into(),
    )
}

fn selection() -> Vec<WindowId> {
    vec![TAB]
}

#[test]
fn session_focus_requires_the_original_tab_and_destination() {
    for active in [Some(TAB), None] {
        let mut view = Workspace::default();
        view.update(&grouped("1", 1, None)).unwrap();
        view.assign_tabs(selection(), Some(BUILD), Some(TAB))
            .unwrap();
        view.update(&grouped("1", 2, None)).unwrap();
        assert!(
            !view.take_session_change(Some(TAB)),
            "followed before placement"
        );
        view.update(&grouped("1", 3, Some(BUILD))).unwrap();
        assert_eq!(
            view.take_session_change(active),
            active.is_some(),
            "focus followed another tab"
        );
        assert!(!view.take_session_change(Some(TAB)), "followed twice");
    }
}

#[test]
fn rejected_and_restarted_session_assignments_cannot_redirect_the_view() {
    let mut view = Workspace::default();
    view.update(&grouped("1", 1, None)).unwrap();
    let submit = |view: &mut Workspace| {
        view.assign_tabs(selection(), Some(BUILD), Some(TAB))
            .unwrap()
    };
    let canceled = submit(&mut view);
    assert!(
        view.reject_catalog_edit(&canceled),
        "missed a current failure"
    );
    view.update(&grouped("1", 2, Some(BUILD))).unwrap();
    assert!(
        !view.take_session_change(Some(TAB)),
        "followed a rejected transfer"
    );
    view.update(&grouped("1", 3, None)).unwrap();
    let old = submit(&mut view);
    view.update(&grouped("2", 1, Some(BUILD))).unwrap();
    assert!(!view.reject_catalog_edit(&old), "disclosed a stale error");
    assert!(
        !view.take_session_change(Some(TAB)),
        "followed a replaced host"
    );
    view.disconnect();
    assert!(
        matches!(
            view.assign_tabs(selection(), None, Some(TAB)),
            Err(Rejection::Disconnected)
        ),
        "accepted a cached assignment"
    );
}

#[test]
fn a_failed_earlier_request_cannot_cancel_a_later_transfer() {
    let mut view = Workspace::default();
    view.update(&grouped("1", 1, None)).unwrap();
    let first = view
        .assign_tabs(selection(), Some(TEST), Some(TAB))
        .unwrap();
    view.assign_tabs(selection(), Some(BUILD), Some(TAB))
        .unwrap();
    view.reject_catalog_edit(&first);
    view.update(&grouped("1", 2, Some(TEST))).unwrap();
    assert!(
        !view.take_session_change(Some(TAB)),
        "followed the wrong session"
    );
    view.update(&grouped("1", 3, Some(BUILD))).unwrap();
    assert!(
        view.take_session_change(Some(TAB)),
        "lost the current assignment"
    );
}

#[test]
fn session_save_admission_reports_why_it_cannot_reserve_work() {
    let host = Host::local("test".into(), || unreachable!());
    let mut view = Workspace::default();
    let save = SessionSave::Create(None);
    assert_eq!(
        view.check_session_save(&host, &save),
        Err(Rejection::Disconnected)
    );
    assert!(matches!(
        view.save_session_work(&host, save),
        Err(Rejection::Disconnected)
    ));
    view.update(&grouped("1", 1, None)).unwrap();
    assert!(matches!(
        view.assign_tabs(selection(), Some(CLOSED), Some(TAB)),
        Err(Rejection::SessionClosed)
    ));
    for (save, rejection) in [
        (
            SessionSave::Rename(TEST, String::new()),
            Rejection::InvalidSessionName,
        ),
        (
            SessionSave::Create(Some("  ".into())),
            Rejection::InvalidSessionName,
        ),
        (
            SessionSave::Create(Some("a".repeat(32))),
            Rejection::InvalidSessionName,
        ),
        (
            SessionSave::Rename(CLOSED, "Closed".into()),
            Rejection::SessionClosed,
        ),
    ] {
        assert_eq!(view.check_session_save(&host, &save), Err(rejection));
        assert!(matches!(view.save_session_work(&host, save), Err(error) if error == rejection));
        assert!(view.pending_session().is_none());
    }

    let work = view
        .save_session_work(&host, SessionSave::Create(None))
        .unwrap();
    let pending = view.pending_session().unwrap().clone();
    let other = SessionSave::Rename(TEST, "New name".into());
    assert_eq!(
        view.check_session_save(&host, &other),
        Err(Rejection::SessionSavePending)
    );
    assert!(matches!(
        view.save_session_work(&host, other.clone()),
        Err(Rejection::SessionSavePending)
    ));
    assert!(view.pending_session().unwrap().matches(&pending));
    drop(work);
    view.disconnect();
    assert!(matches!(
        view.save_session_work(&host, other),
        Err(Rejection::Disconnected)
    ));
}

#[test]
fn session_save_tracks_one_request_across_catalog_and_reply_order() {
    let host = Host::local("test".into(), || unreachable!());
    for reply_first in [true, false] {
        let mut view = Workspace::default();
        view.update(&grouped("1", 1, None)).unwrap();
        let rename = |view: &mut Workspace| {
            let _work = view
                .save_session_work(&host, SessionSave::Rename(TEST, "Test".into()))
                .unwrap();
            view.pending_session().unwrap().clone()
        };
        let old = rename(&mut view);
        assert_eq!(
            view.check_session_save(&host, &SessionSave::Create(None)),
            Err(Rejection::SessionSavePending)
        );
        view.cancel_session_save();
        let current = rename(&mut view);
        assert!(!view.finish_session_save(&old));
        if reply_first {
            assert!(view.finish_session_save(&current));
        }
        view.update(&grouped("1", 2, Some(BUILD))).unwrap();
        assert_eq!(view.finish_session_save(&current), !reply_first);
        assert!(!view.finish_session_save(&current));
        assert_eq!(
            view.check_session_save(&host, &SessionSave::Create(None)),
            Ok(())
        );
    }
}

#[test]
fn session_save_cannot_redirect_a_reconnected_view() {
    let directory = tempfile::tempdir().unwrap();
    let host = Host::directory(directory.path()).unwrap();
    for restart in [false, true] {
        let mut view = Workspace::default();
        view.update(&grouped("1", 1, None)).unwrap();
        let old_work = view
            .save_session_work(&host, SessionSave::Create(None))
            .unwrap();
        let old = view.pending_session().unwrap().clone();
        if restart {
            view.update(&grouped("2", 1, None)).unwrap();
        } else {
            view.disconnect();
            assert!(view.pending_session().is_none());
            view.update(&grouped("1", 2, None)).unwrap();
        }
        let _current_work = view
            .save_session_work(&host, SessionSave::Create(None))
            .unwrap();
        let current = view.pending_session().unwrap().clone();
        assert!(view.finish(old_work.run(), Instant::now()).is_none());
        assert!(!view.finish_session_save(&old));
        assert!(view.finish_session_save(&current));
    }
}

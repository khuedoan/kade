use super::PaneLabel;
use crate::Error;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::terminal::Address;
use kade_protocol::{ErrorCode, ProcessRef, Rejection};
use std::io;

fn process() -> ProcessRef {
    Address::decode(&[1; 48]).unwrap()
}

fn refused(message: &str) -> Error {
    Rejection::decode(&ErrorCode::Rejected.encode(message))
        .unwrap()
        .into()
}

fn version(revision: u64) -> CatalogVersion {
    CatalogVersion {
        epoch: process().boot,
        revision,
    }
}

#[test]
fn a_receipt_can_arrive_before_older_catalog_updates() {
    let mut label = PaneLabel::new(None);
    let edit = label
        .propose(process(), Some("Review".into()), &version(1))
        .unwrap();
    assert_eq!(label.visible(), Some("Review"));
    assert_eq!(label.saved(), None);

    let done = label
        .finish(&edit, Ok(version(4)), Some(&version(1)))
        .unwrap();
    assert!(done.changed.unwrap() && done.next.is_none());
    assert!(!label.observe(&version(3), Some("Older")));
    assert_eq!(label.visible(), Some("Review"));
    assert_eq!(label.saved(), Some("Review"));

    assert!(!label.observe(&version(4), Some("Review")));
    assert!(label.observe(&version(5), Some("Another client")));
    assert_eq!(label.visible(), Some("Another client"));
}

#[test]
fn a_later_catalog_edit_wins_over_a_delayed_receipt() {
    let mut label = PaneLabel::new(None);
    let edit = label
        .propose(process(), Some("Proposed".into()), &version(1))
        .unwrap();
    assert!(label.observe(&version(7), Some("Someone else")));
    assert_eq!(label.visible(), Some("Proposed"));

    let done = label
        .finish(&edit, Ok(version(6)), Some(&version(7)))
        .unwrap();
    assert!(!done.changed.unwrap());
    assert_eq!(label.visible(), Some("Someone else"));
}

#[test]
fn a_rejection_sends_only_the_latest_edit_and_a_stale_reply_cannot_clear_it() {
    let mut label = PaneLabel::new(Some("Before".into()));
    let first = label
        .propose(process(), Some("First".into()), &version(1))
        .unwrap();
    assert!(
        label
            .propose(process(), Some("Second".into()), &version(1))
            .is_none()
    );
    assert!(label.propose(process(), None, &version(1)).is_none());
    assert!(label.observe(&version(2), Some("External")));
    assert_eq!(label.visible(), None);

    let done = label
        .finish(&first, Err(refused("Rejected")), Some(&version(2)))
        .unwrap();
    assert_eq!(done.changed.unwrap_err().to_string(), "Rejected");
    let clear = done.next.unwrap();
    assert_eq!(clear.process(), process());
    assert!(clear.label().is_none());
    assert!(
        label
            .finish(&first, Ok(version(3)), Some(&version(2)))
            .is_none()
    );
    assert_eq!(label.visible(), None);

    let rejected = label
        .finish(&clear, Err(refused("Rejected")), Some(&version(2)))
        .unwrap();
    assert!(rejected.next.is_none());
    assert_eq!(label.visible(), Some("External"));
}

#[test]
fn a_lost_reply_never_retries_the_same_request_or_undoes_a_published_label() {
    for published in [false, true] {
        let mut label = PaneLabel::new(None);
        let edit = label
            .propose(process(), Some("Review".into()), &version(1))
            .unwrap();
        assert!(
            label
                .propose(process(), Some("Review".into()), &version(1))
                .is_none()
        );
        if published {
            assert!(label.observe(&version(2), Some("Review")));
        }

        let fault = io::Error::from(io::ErrorKind::UnexpectedEof);
        let done = label.finish(&edit, Err(fault.into()), None).unwrap();
        assert!(done.changed.is_err() && done.next.is_none());
        assert_eq!(label.visible(), published.then_some("Review"));
        assert_eq!(label.observe(&version(3), Some("Review")), !published);
        assert_eq!(label.visible(), Some("Review"));
    }
}

#[test]
fn a_restarted_host_cannot_receive_old_queued_changes() {
    let mut label = PaneLabel::new(None);
    let before = label
        .propose(process(), Some("Old".into()), &version(1))
        .unwrap();
    assert!(label.propose(process(), None, &version(1)).is_none());
    assert!(label.restart());
    let new = CatalogVersion {
        epoch: Address::decode(&[2; 48]).unwrap().boot,
        revision: 1,
    };
    assert!(label.observe(&new, Some("New host")));
    assert!(label.finish(&before, Ok(version(9)), Some(&new)).is_none());
    assert_eq!(label.visible(), Some("New host"));
}

#[test]
fn a_receipt_from_a_restarted_host_does_not_send_a_queued_edit() {
    let mut label = PaneLabel::new(Some("Before".into()));
    let sent = label
        .propose(process(), Some("New".into()), &version(1))
        .unwrap();
    assert!(label.propose(process(), None, &version(1)).is_none());

    let mut other = version(1);
    other.epoch = Address::decode(&[2; 48]).unwrap().boot;
    let done = label.finish(&sent, Ok(other), Some(&version(8))).unwrap();
    assert!(
        done.next.is_none(),
        "queued rename targeted a different host run"
    );
    done.changed.expect_err("rename crossed a host restart");
    assert_eq!(label.visible(), Some("Before"));
}

#[test]
fn a_repeat_after_another_client_renames_the_pane_is_a_new_edit() {
    let mut label = PaneLabel::new(Some("Before".into()));
    let first = label
        .propose(process(), Some("Review".into()), &version(1))
        .unwrap();
    assert!(label.observe(&version(7), Some("External")));
    assert!(
        label
            .propose(process(), Some("Review".into()), &version(7))
            .is_none()
    );

    let done = label
        .finish(&first, Ok(version(6)), Some(&version(7)))
        .unwrap();
    let next = done.next.expect("the second submit must reach the host");
    assert!(!first.matches(&next));
    assert_eq!(label.visible(), Some("Review"));
    assert_eq!(label.saved(), Some("External"));

    let done = label
        .finish(&next, Ok(version(8)), Some(&version(7)))
        .unwrap();
    assert!(done.changed.unwrap() && done.next.is_none());
    assert_eq!(label.saved(), Some("Review"));
}

#[test]
fn a_repeat_before_another_client_changes_the_name_does_not_undo_their_edit() {
    let mut label = PaneLabel::new(None);
    let first = label
        .propose(process(), Some("Review".into()), &version(1))
        .unwrap();
    assert!(
        label
            .propose(process(), Some("Review".into()), &version(1))
            .is_none()
    );
    assert!(label.observe(&version(7), Some("External")));

    let done = label
        .finish(&first, Ok(version(6)), Some(&version(7)))
        .unwrap();
    assert!(!done.changed.unwrap() && done.next.is_none());
    assert_eq!(label.visible(), Some("External"));
}

#[test]
fn a_repeat_already_confirmed_by_the_host_needs_no_other_request() {
    let mut label = PaneLabel::new(None);
    let first = label
        .propose(process(), Some("Review".into()), &version(1))
        .unwrap();
    assert!(
        label
            .propose(process(), Some("Review".into()), &version(1))
            .is_none()
    );

    let done = label
        .finish(&first, Ok(version(6)), Some(&version(5)))
        .unwrap();
    assert!(done.changed.unwrap() && done.next.is_none());
    assert_eq!(label.visible(), Some("Review"));
}

#[test]
fn a_lost_reply_requires_a_known_host_for_the_next_queued_change() {
    for current in [None, Some(version(6))] {
        let mut label = PaneLabel::new(None);
        let first = label
            .propose(process(), Some("First".into()), &version(1))
            .unwrap();
        assert!(
            label
                .propose(process(), Some("Next".into()), &version(1))
                .is_none()
        );

        let failure = io::Error::from(io::ErrorKind::UnexpectedEof);
        let done = label
            .finish(&first, Err(failure.into()), current.as_ref())
            .unwrap();
        done.changed.expect_err("lost replies must be reported");
        if current.is_some() {
            let next = done.next.expect("queued change may try the original host");
            assert_eq!(next.epoch(), process().boot);
            assert_eq!(next.label(), Some("Next"));
        } else {
            assert!(done.next.is_none(), "no known host for the queued change");
            assert_eq!(label.visible(), None);
        }
    }
}

#[test]
fn a_bad_receipt_cannot_replace_a_newer_confirmed_name() {
    let mut label = PaneLabel::new(None);
    let first = label
        .propose(process(), Some("First".into()), &version(1))
        .unwrap();
    assert!(
        label
            .propose(process(), Some("Second".into()), &version(1))
            .is_none()
    );
    let next = label
        .finish(&first, Ok(version(6)), Some(&version(3)))
        .unwrap()
        .next
        .unwrap();

    let done = label
        .finish(&next, Ok(version(4)), Some(&version(3)))
        .unwrap();
    done.changed.expect_err("accepted an older commit");
    assert_eq!(label.visible(), Some("First"));
    assert!(
        !label.observe(&version(5), Some("Between")),
        "lost the earlier receipt"
    );
    assert!(label.observe(&version(7), Some("Another client")));
    assert_eq!(label.visible(), Some("Another client"));
}

#[test]
fn repeats_cannot_overwrite_another_clients_return_to_the_original_name() {
    for published_first in [false, true] {
        let mut label = PaneLabel::new(Some("Original".into()));
        let sent = label
            .propose(process(), Some("Review".into()), &version(1))
            .unwrap();

        if published_first {
            assert!(!label.observe(&version(7), Some("Original")));
        }
        let visible = if published_first {
            version(7)
        } else {
            version(1)
        };
        assert!(
            label
                .propose(process(), Some("Review".into()), &visible)
                .is_none()
        );
        if !published_first {
            assert!(!label.observe(&version(7), Some("Original")));
        }
        assert!(!label.observe(&version(8), Some("Original")));

        let done = label
            .finish(&sent, Ok(version(6)), Some(&version(8)))
            .unwrap();
        assert_eq!(
            done.next.is_some(),
            published_first,
            "wrong order for repeat"
        );
        assert_eq!(label.saved(), Some("Original"));
    }
}

#[test]
fn failed_rename_cannot_retarget_a_queued_edit_to_a_different_run() {
    let mut label = PaneLabel::new(Some("Before".into()));
    let current = version(3);
    let first = label
        .propose(process(), Some("First".into()), &current)
        .unwrap();
    assert!(
        label
            .propose(process(), Some("Second".into()), &current)
            .is_none()
    );
    let mut restarted = version(1);
    restarted.epoch = Address::decode(&[2; 48]).unwrap().boot;
    let done = label
        .finish(&first, Err(refused("Restarted")), Some(&restarted))
        .unwrap();
    assert!(
        done.next.is_none(),
        "the host changed while a rename was pending"
    );
    assert_eq!(label.visible(), Some("Before"));
}

#[test]
fn an_edit_for_a_new_process_supersedes_old_replies() {
    let mut label = PaneLabel::new(None);
    let old = label
        .propose(process(), Some("old".into()), &version(2))
        .unwrap();
    let mut replacement = process();
    replacement.process = Address::decode(&[2; 48]).unwrap().process;
    let new = label
        .propose(replacement, Some("new".into()), &version(3))
        .unwrap();
    assert_eq!(new.process(), replacement);
    assert!(
        label
            .finish(&old, Ok(version(4)), Some(&version(3)))
            .is_none()
    );
    assert_eq!(label.visible(), Some("new"));
    assert!(
        label
            .finish(&new, Ok(version(5)), Some(&version(3)))
            .unwrap()
            .changed
            .unwrap()
    );
    assert_eq!(label.saved(), Some("new"));
}

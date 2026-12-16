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

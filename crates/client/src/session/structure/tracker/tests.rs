use super::{
    CatalogVersion, Completion, EditReceipt, MAX_PANES_PER_WINDOW, ReadyEdit, StructureEdit,
    StructureRequest, StructureTracker, Submission,
};
use crate::Error;
use crate::host::Host;
use crate::session::SessionScope;
use crate::session::structure::{
    Admission, Handoff, LaunchDirectory, LaunchTarget, NewTerminal, Rejection,
};
use kade_protocol::api::window::{LayoutEdit, SplitDirection, SplitRatio, SplitResize};
use kade_protocol::terminal::{Address, Geometry};
use kade_protocol::{BootId, ProcessRef, WindowId};
use std::num::NonZeroU128;
use std::sync::mpsc;

const RUN: BootId = BootId(NonZeroU128::MIN);
const OTHER: BootId = BootId(NonZeroU128::new(2).unwrap());
const TAB: WindowId = WindowId(NonZeroU128::MIN);

fn split(admission: mpsc::Sender<Admission>, number: usize) -> StructureEdit {
    StructureEdit::Open(NewTerminal {
        pane: crate::test_pane(number),
        target: LaunchTarget::Split {
            anchor: crate::test_pane(1),
            direction: SplitDirection::Right,
            bounds: None,
        },
        admission,
    })
}

fn version(revision: u64) -> CatalogVersion {
    CatalogVersion {
        epoch: RUN,
        revision,
    }
}

fn target(name: &str) -> ProcessRef {
    Address::decode(&[name.as_bytes()[0]; 48]).unwrap()
}

fn resize(second: &str, percent: u8) -> StructureEdit {
    StructureEdit::Layout(LayoutEdit::Split(SplitResize::Divider {
        first: target("left"),
        second: target(second),
        ratio: SplitRatio::from_percent(percent).unwrap(),
    }))
}

fn submit(edits: &mut StructureTracker, edit: StructureEdit) -> Submission {
    edits
        .submit(TAB, version(0), edit)
        .expect("admitted change")
}

fn enqueue(edits: &mut StructureTracker, edit: StructureEdit) {
    assert!(
        matches!(submit(edits, edit), Submission::Queued),
        "lost queued edit"
    );
}

fn start(edits: &mut StructureTracker) -> StructureRequest {
    let Submission::Send(ReadyEdit { request, .. }) = submit(edits, resize("right", 50)) else {
        panic!("first edit should start immediately")
    };
    request
}

#[test]
fn only_the_latest_unsent_position_of_the_same_divider_is_needed() {
    let mut edits = StructureTracker::default();
    let mut request = start(&mut edits);

    for edit in [
        resize("right", 55),
        resize("right", 60),
        resize("bottom", 70),
        StructureEdit::Layout(LayoutEdit::Split(SplitResize::Balance)),
        resize("bottom", 80),
    ] {
        assert!(
            matches!(submit(&mut edits, edit), Submission::Queued),
            "overtook an earlier edit"
        );
    }

    for expected in [Some(60), Some(70), None, Some(80)] {
        let Some((
            Completion::Send(ReadyEdit {
                request: next,
                edit,
            }),
            Ok(()),
        )) = edits.complete(&request, Ok(None), &version(1))
        else {
            panic!("missing queued edit");
        };
        let actual = match edit {
            StructureEdit::Layout(LayoutEdit::Split(SplitResize::Divider { ratio, .. })) => {
                Some(ratio.percent())
            }
            StructureEdit::Layout(LayoutEdit::Split(SplitResize::Balance)) => None,
            _ => panic!("unexpected edit"),
        };
        assert_eq!(actual, expected, "changed order or wrong divider");
        assert_eq!(next.epoch(), RUN, "lost the original host run");
        request = next;
    }

    assert!(
        matches!(
            edits.complete(&request, Ok(None), &version(1)),
            Some((Completion::Settled, Ok(())))
        ),
        "an unnecessary extra request is pending"
    );
}

#[test]
fn an_older_catalog_cannot_undo_a_newer_resize() {
    let mut edits = StructureTracker::default();
    let request = start(&mut edits);
    edits.observe(&version(41), |_, _| true);
    assert!(edits.pending(TAB), "no reply yet");

    let saved = edits.complete(
        &request,
        Ok(Some(EditReceipt::Updated(version(43)))),
        &version(41),
    );
    assert!(
        matches!(saved, Some((Completion::Settled, Ok(())))),
        "receipt outran the catalog"
    );
    edits.observe(&version(42), |_, _| true);
    assert!(edits.pending(TAB), "accepted an old catalog");

    let next = start(&mut edits);
    let failed = edits.complete(&next, Err(Error::Denied), &version(42));
    assert!(
        matches!(failed, Some((Completion::Settled, Err(_)))),
        "lost earlier confirmation"
    );
    edits.observe(&version(43), |_, _| true);
    assert!(!edits.pending(TAB), "catalog caught up");
}

#[test]
fn a_closed_or_replaced_tab_cancels_launches_and_invalidates_its_reply() {
    for epoch in [RUN, OTHER] {
        let mut edits = StructureTracker::default();
        let first = start(&mut edits);
        let (tx, rx) = mpsc::channel();
        enqueue(&mut edits, split(tx, 2));

        let current = CatalogVersion {
            epoch,
            revision: 10,
        };
        edits.observe(&current, |_, _| epoch == OTHER);
        assert!(
            matches!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected)),
            "launch survived its tab"
        );

        let replacement = start(&mut edits);
        assert!(
            edits.complete(&first, Ok(None), &current).is_none(),
            "accepted a stale reply"
        );
        assert!(edits.pending(replacement.tab()), "cleared the replacement");
    }
}

#[test]
fn a_full_queue_can_still_replace_the_last_absolute_position() {
    let mut edits = StructureTracker::default();
    start(&mut edits);
    for _ in 1..MAX_PANES_PER_WINDOW {
        enqueue(
            &mut edits,
            StructureEdit::Layout(LayoutEdit::Split(SplitResize::Balance)),
        );
    }

    assert!(edits.full_queue_tail(TAB).is_none());
    for percent in [40, 45, 55] {
        assert!(edits.can_resize(TAB, &target("left"), &target("right")));
        assert!(
            matches!(
                submit(&mut edits, resize("right", percent)),
                Submission::Queued
            ),
            "rejected a newer position"
        );
    }

    assert!(edits.full_queue_tail(TAB).is_some());
    assert!(edits.full_queue_tail(WindowId(NonZeroU128::MAX)).is_none());
    assert!(!edits.can_resize(TAB, &target("right"), &target("left")));
    assert!(!edits.can_resize(TAB, &target("left"), &target("other")));
    assert!(
        matches!(
            edits.submit(TAB, version(0), resize("other", 55)),
            Err(Rejection::Full)
        ),
        "unbounded backlog"
    );
    let Ok(_intervening) = edits.order.command() else {
        panic!("no preceding input")
    };
    assert!(edits.full_queue_tail(TAB).is_some());
    assert!(!edits.can_resize(TAB, &target("left"), &target("right")));
    assert!(matches!(
        edits.submit(TAB, version(0), resize("right", 60)),
        Err(Rejection::Full)
    ));
}

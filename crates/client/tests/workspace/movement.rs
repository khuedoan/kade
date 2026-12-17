use super::{OTHER, TAB, revision};
use kade_client::Error;
use kade_client::host::HostSnapshot;
use kade_client::session::structure::Rejection;
use kade_client::workspace::{MoveTarget, Workspace};
use kade_protocol::WindowId;
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::window::{MoveSplit, SplitAxis, SplitRatio, SplitSide, TiledLayout};
use std::sync::Arc;

fn split_tabs(id: WindowId) -> Arc<HostSnapshot> {
    let workspace = revision("1", 2, 50);
    let tab = |id: WindowId, pane: &str| {
        let mut entry = workspace.windows[0].clone();
        entry.id = id;
        entry.focus.is_active = id == TAB;
        entry.focus.focused_block_id = workspace
            .catalog
            .process(pane)
            .expect("pane in the catalog")
            .block;
        entry.layout.blocks = vec![entry.focus.focused_block_id];
        entry.layout.tree = TiledLayout::Pane { pane: 0 };
        entry
    };
    Arc::new(
        WorkspaceSnapshot {
            catalog: workspace.catalog.clone(),
            windows: vec![tab(TAB, "editor"), tab(id, "shell")],
        }
        .into(),
    )
}

fn pane(workspace: &HostSnapshot, name: &str) -> TerminalBinding {
    TerminalBinding {
        name: name.into(),
        process: workspace.catalog.process(name).expect("fixture pane"),
    }
}

#[test]
fn a_move_follows_the_process_once_in_either_reply_order() {
    for catalog_first in [true, false] {
        let original = revision("1", 1, 50);
        let mut structure = Workspace::default();
        structure.update(&original).unwrap();
        let moving = pane(&original, "shell");
        let change = structure
            .begin_move(TAB, &moving, MoveTarget::NewTab)
            .unwrap();
        let placed = split_tabs(change.destination());
        let receipt = placed.catalog.version;

        assert!(
            matches!(
                structure.begin_move(TAB, &moving, MoveTarget::NewTab),
                Err(Rejection::Full)
            ),
            "admitted a competing move"
        );
        if !catalog_first {
            assert_eq!(
                structure
                    .complete_move(&change, Ok(receipt))
                    .unwrap()
                    .unwrap(),
                receipt
            );
            assert!(structure.complete_move(&change, Ok(receipt)).is_none());
            assert!(
                structure.take_moved_pane().is_none(),
                "followed a receipt without a placement"
            );
        }
        structure.update(&placed).unwrap();
        assert!(
            structure.move_destination().is_none(),
            "the view must be free to ignore a focus change"
        );

        let moved = structure.take_moved_pane().expect("new placement");
        assert_eq!(
            moved.destination.id,
            change.destination(),
            "moved to the wrong tab"
        );
        assert_eq!(moved.process, moving.process, "moved the wrong process");
        if catalog_first {
            assert!(structure.complete_move(&change, Ok(receipt)).is_none());
        }
        assert!(
            structure.move_destination().is_none() && structure.take_moved_pane().is_none(),
            "followed the same move twice"
        );
    }
}

#[test]
fn lean_move_admission() -> anyhow::Result<()> {
    let snapshot = split_tabs(OTHER);
    let editor = pane(&snapshot, "editor");
    let shell = pane(&snapshot, "shell");

    for line in include_str!("../fixtures/move-admission.tsv").lines() {
        let [source_exit, anchor_exit, window, process, after, accepted]: [&str; 6] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let mut view = Workspace::default();
        view.update(&snapshot).unwrap();
        if source_exit.parse()? {
            view.exited(editor.process);
        }
        if anchor_exit.parse()? {
            view.exited(shell.process);
        }

        let mut moving = editor.clone();
        if process == "2" {
            moving.process = shell.process;
        }
        let from = if window == "1" { TAB } else { OTHER };
        let target = match after {
            "0" => MoveTarget::NewTab,
            "1" | "2" => MoveTarget::Tab(MoveSplit {
                id: OTHER,
                anchor: Some(
                    (if after == "1" {
                        editor.process
                    } else {
                        shell.process
                    })
                    .into(),
                ),
                axis: SplitAxis::Vertical,
                side: SplitSide::After,
                ratio: None,
            }),
            _ => anyhow::bail!("Unknown anchor in {line}"),
        };
        let result = view.begin_move(from, &moving, target);
        assert_eq!(result.is_ok(), accepted.parse::<bool>()?, "{line}");
        assert_eq!(view.move_destination().is_some(), result.is_ok(), "{line}");
    }
    Ok(())
}

#[test]
fn a_process_exit_blocks_a_move_before_the_catalog_catches_up() {
    let original = split_tabs(OTHER);
    let mut view = Workspace::default();
    view.update(&original).unwrap();
    let editor = pane(&original, "editor");
    let shell = pane(&original, "shell");

    view.exited(editor.process);
    assert!(matches!(
        view.begin_move(TAB, &editor, MoveTarget::NewTab),
        Err(Rejection::TabChanged)
    ));
    let target = MoveTarget::Tab(MoveSplit {
        id: TAB,
        anchor: Some(editor.process.into()),
        axis: SplitAxis::Vertical,
        side: SplitSide::After,
        ratio: None,
    });
    assert!(matches!(
        view.begin_move(OTHER, &shell, target),
        Err(Rejection::TabChanged)
    ));
    assert!(view.move_destination().is_none());
    view.begin_move(OTHER, &shell, MoveTarget::NewTab).unwrap();
}

#[test]
fn a_changed_process_or_owner_rejects_a_move_before_submission() {
    let original = split_tabs(OTHER);
    let mut structure = Workspace::default();
    structure.update(&original).unwrap();
    let editor = pane(&original, "editor");
    let wrong_anchor = MoveTarget::Tab(MoveSplit {
        id: original.tabs()[1].id,
        anchor: Some(editor.process.into()),
        axis: SplitAxis::Vertical,
        side: SplitSide::After,
        ratio: None,
    });
    assert!(
        matches!(
            structure.begin_move(TAB, &editor, wrong_anchor),
            Err(Rejection::TabChanged)
        ),
        "accepted an anchor from the source tab"
    );
    assert!(
        matches!(
            structure.begin_move(TAB, &pane(&original, "shell"), MoveTarget::NewTab),
            Err(Rejection::TabChanged)
        ),
        "moved a pane from another tab"
    );
    let mut stale = editor.clone();
    stale.process = pane(&original, "shell").process;
    assert!(
        matches!(
            structure.begin_move(TAB, &stale, MoveTarget::NewTab),
            Err(Rejection::TabChanged)
        ),
        "accepted a different process with the same name"
    );
    assert!(
        structure.move_destination().is_none(),
        "an invalid move took a reservation"
    );
    structure.disconnect();
    assert!(
        matches!(
            structure.begin_move(TAB, &editor, MoveTarget::NewTab),
            Err(Rejection::Disconnected)
        ),
        "sent a move on a cached catalog"
    );
}

#[test]
fn a_receipt_cannot_bind_a_replacement_or_finish_another_views_request() {
    let original = revision("1", 1, 50);
    let mut structure = Workspace::default();
    let mut other = Workspace::default();
    let moving = pane(&original, "shell");
    let start = |view: &mut Workspace| {
        view.update(&original).unwrap();
        view.begin_move(TAB, &moving, MoveTarget::NewTab).unwrap()
    };
    let change = start(&mut structure);
    let foreign = start(&mut other);
    assert!(
        structure
            .complete_move(&foreign, Err(Error::ReceiptRun))
            .is_none()
    );
    assert!(
        structure.move_destination().is_some(),
        "accepted a reply from another view"
    );

    let mut newer = WorkspaceSnapshot::clone(&split_tabs(change.destination()));
    newer.catalog.terminals[0].process_id =
        serde_json::from_value(serde_json::json!("8".repeat(32))).unwrap();
    let newer = Arc::new(HostSnapshot::from(newer));
    structure.update(&newer).unwrap();
    assert!(
        structure
            .complete_move(&change, Ok(newer.catalog.version))
            .is_none()
    );
    assert!(
        structure.take_moved_pane().is_none(),
        "followed a replacement process"
    );
    assert!(
        structure.move_destination().is_none(),
        "superseded move blocked the next request"
    );

    other.update(&revision("2", 1, 50)).unwrap();
    assert!(
        other.move_destination().is_none(),
        "a move survived a restart"
    );
    assert!(
        other
            .complete_move(&foreign, Err(Error::ReceiptRun))
            .is_none()
    );
}

#[test]
fn a_process_exit_cancels_a_move_before_its_reply_or_focus_change() {
    for placed in [false, true] {
        let mut view = Workspace::default();
        let original = revision("1", 1, 50);
        view.update(&original).unwrap();
        let moving = pane(&original, "shell");
        let process = moving.process;
        let change = view.begin_move(TAB, &moving, MoveTarget::NewTab).unwrap();
        if placed {
            view.update(&split_tabs(change.destination())).unwrap();
        }

        view.exited(process);
        assert!(
            view.move_destination().is_none(),
            "exit kept the move pending"
        );
        assert!(view.take_moved_pane().is_none(), "focused a dead process");
        assert!(
            view.complete_move(&change, Err(Error::ReceiptRun))
                .is_none()
        );
    }
}

#[test]
fn a_later_placement_cancels_an_unread_focus_change() {
    let mut view = Workspace::default();
    let original = revision("1", 1, 50);
    view.update(&original).unwrap();
    let change = view
        .begin_move(TAB, &pane(&original, "shell"), MoveTarget::NewTab)
        .unwrap();
    view.update(&split_tabs(change.destination())).unwrap();
    view.update(&revision("1", 3, 50)).unwrap();
    assert!(
        view.move_destination().is_none() && view.take_moved_pane().is_none(),
        "the pane moved again before focus changed"
    );
    let next = view
        .begin_move(TAB, &pane(&original, "shell"), MoveTarget::NewTab)
        .expect("next move");
    assert!(
        view.complete_move(&change, Err(Error::ReceiptRun))
            .is_none()
    );
    assert!(
        view.move_destination().is_some(),
        "a delayed failure canceled a later move"
    );
    assert!(
        matches!(
            view.complete_move(&next, Err(Error::ReceiptRun)),
            Some(Err(Error::ReceiptRun))
        ),
        "lost a live rejection"
    );
    assert!(
        view.move_destination().is_none(),
        "rejected move retained its reservation"
    );
}

#[test]
fn placing_a_pane_in_an_existing_tab_survives_reconnect_to_the_same_run() {
    let mut view = Workspace::default();
    let destination = OTHER;
    let original = split_tabs(destination);
    view.update(&original).unwrap();
    let target = MoveTarget::Tab(MoveSplit {
        id: destination,
        anchor: original.catalog.process("shell").map(Into::into),
        axis: SplitAxis::Vertical,
        side: SplitSide::After,
        ratio: None,
    });
    let change = view
        .begin_move(TAB, &pane(&original, "editor"), target)
        .unwrap();
    let joined = revision("1", 3, 50);
    let mut tabs = joined.windows.clone();
    tabs[0].id = destination;
    let TiledLayout::Split { axis, .. } = &mut tabs[0].layout.tree else {
        panic!("expected two panes");
    };
    *axis = SplitAxis::Vertical;
    let snapshot = WorkspaceSnapshot {
        catalog: joined.catalog.clone(),
        windows: tabs,
    };
    view.disconnect();
    assert_eq!(
        view.complete_move(&change, Ok(joined.catalog.version))
            .unwrap()
            .unwrap(),
        joined.catalog.version
    );
    assert!(view.take_moved_pane().is_none(), "followed a stale tab");
    view.update(&Arc::new(snapshot.into())).unwrap();
    let moved = view.take_moved_pane().expect("confirmed placement");
    assert_eq!(
        moved.destination.id, destination,
        "changed the selected destination"
    );
    assert_eq!(
        moved.process,
        pane(&original, "editor").process,
        "lost the moving pane"
    );
}

fn beside_editor(original: &HostSnapshot) -> MoveTarget {
    MoveTarget::Tab(MoveSplit {
        id: TAB,
        anchor: original.catalog.process("editor").map(Into::into),
        axis: SplitAxis::Horizontal,
        side: SplitSide::Before,
        ratio: Some(SplitRatio::from_percent(30).expect("valid split percentage")),
    })
}

#[test]
fn a_same_tab_move_needs_its_receipt_and_a_catalog_at_that_revision() {
    let original = revision("1", 1, 50);
    let intermediate = revision("1", 2, 50);
    let placed = revision("1", 3, 30);
    let moving = pane(&original, "shell");
    let target = beside_editor(&original);

    for catalog_first in [false, true] {
        let mut view = Workspace::default();
        view.update(&original).unwrap();
        let request = view.begin_move(TAB, &moving, target).unwrap();
        view.update(&intermediate).unwrap();
        assert!(view.take_moved_pane().is_none());
        if catalog_first {
            view.update(&placed).unwrap();
            assert!(view.take_moved_pane().is_none());
        }
        let receipt = placed.catalog.version;
        assert_eq!(
            view.complete_move(&request, Ok(receipt)).unwrap().unwrap(),
            receipt
        );
        if !catalog_first {
            assert!(view.take_moved_pane().is_none());
            view.update(&placed).unwrap();
        }
        let confirmed = view.take_moved_pane().expect("confirmed in-tab move");
        assert_eq!(confirmed.process, moving.process);
        assert_eq!(confirmed.destination, placed.windows[0]);
        assert!(view.take_moved_pane().is_none());
    }
}

#[test]
fn a_self_target_or_rejected_same_tab_move_cannot_claim_focus() {
    let original = revision("1", 1, 50);
    let mut view = Workspace::default();
    view.update(&original).unwrap();
    let moving = pane(&original, "shell");
    let split = MoveSplit {
        id: TAB,
        anchor: Some(moving.process.into()),
        axis: SplitAxis::Vertical,
        side: SplitSide::Before,
        ratio: None,
    };
    assert!(matches!(
        view.begin_move(TAB, &moving, MoveTarget::Tab(split)),
        Err(Rejection::TabChanged)
    ));

    let target = MoveTarget::Tab(MoveSplit {
        anchor: None,
        ..split
    });
    let request = view.begin_move(TAB, &moving, target).unwrap();
    view.update(&revision("1", 2, 60)).unwrap();
    assert!(matches!(
        view.complete_move(&request, Err(Error::ReceiptRun)),
        Some(Err(Error::ReceiptRun))
    ));
    assert!(view.move_destination().is_none());
    assert!(view.take_moved_pane().is_none());

    let pending = view.begin_move(TAB, &moving, target).unwrap();
    view.exited(pane(&original, "editor").process);
    assert!(view.move_destination().is_none());
    assert!(
        view.complete_move(&pending, Ok(original.catalog.version))
            .is_none()
    );
    assert!(view.take_moved_pane().is_none());
}

#[test]
fn an_in_tab_move_superseded_before_its_reply_cannot_claim_focus() {
    let original = revision("1", 1, 50);
    let moving = pane(&original, "shell");
    let mut view = Workspace::default();
    view.update(&original).unwrap();
    let request = view
        .begin_move(TAB, &moving, beside_editor(&original))
        .unwrap();
    let committed = revision("1", 2, 30);
    view.update(&committed).unwrap();
    view.update(&revision("1", 3, 70)).unwrap();
    view.complete_move(&request, Ok(committed.catalog.version))
        .unwrap()
        .unwrap();
    assert!(view.take_moved_pane().is_none());
    assert!(view.move_destination().is_none());
}

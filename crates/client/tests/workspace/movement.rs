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

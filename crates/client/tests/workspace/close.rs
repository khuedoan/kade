//! A block close can retire its own window before the reply arrives.

use super::{OTHER, Submission, TAB, Workspace, revision};
use kade_client::Error;
use kade_client::api::close_id;
use kade_client::host::HostSnapshot;
use kade_client::session::structure::{PaneClose, Reply, StructureRequest};
use kade_client::workspace::close::{CloseEvent, UndoTarget};
use kade_protocol::WindowId;
use kade_protocol::api::catalog::{CatalogVersion, WorkspaceSnapshot};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn close(engine: &mut Workspace) -> StructureRequest {
    let edit = vec![PaneClose {
        process: engine.process("shell").expect("live shell"),
        title: "Shell".into(),
    }];
    let Submission::Send(ready) = engine.close_panes(TAB, edit).expect("close admitted") else {
        panic!("expected immediate admission");
    };
    ready.request().clone()
}

fn accepted(request: StructureRequest, expires: Option<Instant>) -> Reply {
    let version = CatalogVersion {
        epoch: request.epoch(),
        revision: 2,
    };
    Reply::Closed(
        request,
        CloseEvent {
            target: UndoTarget::Panes {
                id: TAB,
                close: close_id(),
                panes: vec![super::SHELL],
            },
            name: "Shell".into(),
            version,
            expires,
        },
    )
}

fn removed(view: &HostSnapshot) -> Arc<HostSnapshot> {
    let mut catalog = view.catalog.clone();
    catalog.version.revision += 1;
    catalog.terminals.clear();
    Arc::new(
        WorkspaceSnapshot {
            catalog,
            windows: vec![],
        }
        .into(),
    )
}

#[test]
fn a_close_from_an_earlier_connection_keeps_undo_without_releasing_a_later_turn() {
    let initial = revision("1", 1, 50);
    let mut engine = Workspace::default();
    engine.update(&initial).unwrap();
    let lost = close(&mut engine);
    engine.disconnect();
    engine.update(&initial).unwrap();
    let current = close(&mut engine);
    let expires = Some(Instant::now() + Duration::from_secs(60));
    engine
        .complete(accepted(lost, expires))
        .unwrap()
        .result
        .unwrap();
    assert!(engine.pending_write(TAB));
    assert!(engine.undo_label(Instant::now()).is_none());

    engine.update(&removed(&initial)).unwrap();
    engine.forget_tab(TAB);
    assert_eq!(engine.undo_label(Instant::now()).as_deref(), Some("Shell"));
    assert!(engine.complete(accepted(current, expires)).is_some());
}

#[test]
fn lean_close_order() {
    for line in include_str!("../fixtures/close-order.tsv").lines() {
        let [events, waiting, undo]: [&str; 3] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let mut engine = Workspace::default();
        let mut current = revision("1", 1, 50);
        engine.update(&current).unwrap();
        let request = close(&mut engine);
        let expires = Instant::now() + Duration::from_secs(60);
        let mut now = Instant::now();
        for (index, event) in events.chars().enumerate() {
            match event {
                'M' => {
                    current = removed(&current);
                    if engine.connected() {
                        engine.update(&current).unwrap();
                        engine.forget_tab(TAB);
                    }
                }
                'A' => {
                    let _ = engine.complete(accepted(request.clone(), Some(expires)));
                }
                'N' => {
                    let _ = engine.complete(accepted(request.clone(), None));
                }
                'T' => now = expires,
                'S' => {
                    current = revision("1", current.catalog.version.revision + 1, 50);
                    if engine.connected() {
                        engine.update(&current).unwrap();
                    }
                }
                'X' => {
                    let _ = engine.complete(Reply::Edited(request.clone(), Err(Error::Denied)));
                }
                'D' => engine.disconnect(),
                'R' => {
                    let _ = engine.update(&current);
                }
                'B' => {
                    current = revision(&(index + 2).to_string(), 1, 50);
                    engine.update(&current).unwrap();
                }
                _ => panic!("unknown event {event}"),
            }
        }
        assert_eq!(
            engine.pending_write(TAB),
            waiting.parse::<bool>().unwrap(),
            "{line}"
        );
        assert_eq!(
            engine.undo_label(now).is_some(),
            undo.parse::<bool>().unwrap(),
            "{line}"
        );
    }
}

#[test]
fn group_close_rejects_stale_or_repeated_windows_before_admission() {
    use kade_client::session::structure::Rejection;

    let mut engine = Workspace::default();
    engine.update(&revision("1", 1, 50)).unwrap();
    let close = |engine: &Workspace, windows: &[WindowId]| {
        let tabs = windows
            .iter()
            .map(|&id| engine.review_tab(id, None))
            .collect::<Result<_, _>>()?;
        engine.close_tabs(TAB, tabs, "Shell".into())
    };
    for windows in [&[][..], &[OTHER], &[TAB, TAB]] {
        assert!(matches!(
            close(&engine, windows),
            Err(Rejection::TabChanged)
        ));
    }
    engine.disconnect();
    assert!(matches!(
        close(&engine, &[TAB]),
        Err(Rejection::Disconnected)
    ));
}

#[test]
fn an_invalid_pane_selection_does_not_reserve_an_input_turn() {
    use kade_client::session::structure::Rejection;

    let mut view = Workspace::default();
    view.update(&revision("1", 1, 50)).unwrap();
    let shell = view.process("shell").unwrap();
    let mut stale = shell;
    stale.process = view.process("editor").unwrap().process;
    for items in [vec![], vec![shell, shell], vec![stale]] {
        let edit = items
            .into_iter()
            .map(|process| PaneClose {
                process,
                title: "Shell".into(),
            })
            .collect();
        assert!(matches!(
            view.close_panes(TAB, edit),
            Err(Rejection::TabChanged)
        ));
        assert!(!view.pending_write(TAB));
    }
}

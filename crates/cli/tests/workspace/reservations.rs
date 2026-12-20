use super::fixture::{self, Host};
use super::{tabs, undo};
use kade_protocol::WindowId;

use kade_protocol::api::catalog::{Catalog, RestoreReceipt};
use kade_protocol::api::request::{ApiRequest, BlockRequest, ClientRequest, WindowRequest};
use kade_protocol::api::session::{CloseTarget, UndoSelector};
use kade_protocol::api::window::SplitAxis;
use std::num::NonZeroU128;

const TAB: WindowId =
    WindowId(NonZeroU128::new(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef).unwrap());

#[test]
fn hidden_tab_reservations_match_lean() {
    for line in include_str!("../fixtures/tab-reservations.tsv").lines() {
        let [actions, live, closed_tab, closed_pane, replay]: [&str; 5] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let mut steps = actions.split(',');
        let len = steps.clone().count();
        assert_eq!(
            [live, closed_tab, closed_pane, replay].map(str::len),
            [len; 4]
        );
        let runtime = fixture::private_runtime();
        if actions.contains("expire-") {
            undo::set_undo_period(runtime.path(), 1);
        }
        let host = Host::start(runtime);
        assert_eq!(steps.next(), Some("create"));
        let block = host.tab(&fixture::new_tab(TAB)).layout.blocks[0];
        let primary = host.name(block);
        let pane = if actions.contains("close-pane") {
            "split"
        } else {
            &primary
        };

        let mut undo_receipt = None;
        for (index, action) in steps.enumerate() {
            let held = |flags: &str| flags.as_bytes()[index + 1] == b'1';
            let (before, original) = fixture::observe(&host.socket)();
            let command = match action {
                "create" => Some(fixture::new_tab(TAB)),
                "adopt" => Some(tabs::adopt_main(host.process("main"), TAB)),
                "move-last" => Some(ApiRequest::Block(BlockRequest::Detach { from: TAB, block })),
                "close" => Some(fixture::close_tab(&host.socket, TAB)),
                "close-pane" | "close-last" => {
                    if action == "close-pane" {
                        let anchor = before.process(&primary).unwrap();
                        host.tab(&fixture::split(TAB, pane, anchor, SplitAxis::Horizontal));
                    }
                    Some(ApiRequest::Window(WindowRequest::CloseBlocks {
                        at: host.version(),
                        client: None,
                        source: TAB,
                        terminals: vec![host.process(pane)],
                        close: tabs::CLOSED,
                    }))
                }
                "undo" => {
                    let command = fixture::resolve_undo(&host, None, UndoSelector::Window(TAB));
                    let was_held = closed_tab.as_bytes()[index] == b'1';
                    assert_eq!(command.is_ok(), was_held, "{actions}");
                    command.ok()
                }
                "undo-pane" => Some(ApiRequest::Client(ClientRequest::UndoClose {
                    client: None,
                    target: CloseTarget::Blocks(tabs::CLOSED),
                })),
                "expire-pane" | "expire-tab" => {
                    fixture::wait_for("the host to release the reserved terminal", || {
                        (host.run(&["terminals"]).lines().count() == before.terminals.len() + 1)
                            .then_some(())
                    });
                    None
                }
                _ => panic!("Unknown model action {action}"),
            };
            let rejected = match action {
                "create" | "adopt" => !held(live),
                "undo-pane" => {
                    !held(replay) && (closed_pane.as_bytes()[index] == b'0' || held(closed_pane))
                }
                _ => false,
            };
            if let Some(command) = command {
                if rejected {
                    host.reject(&command);
                } else if action == "undo-pane" {
                    let receipt = restore_pane(&host, &command);
                    if held(replay) {
                        assert_eq!(undo_receipt.as_ref(), Some(&receipt));
                    }
                    undo_receipt = Some(receipt);
                } else {
                    host.edit(&command);
                }
            }

            let (catalog, tabs) = fixture::observe(&host.socket)();
            let context = format!("{actions} at {action}");
            assert_eq!(tabs.len(), usize::from(held(live)), "{context}");
            if let Some(tab) = tabs.first() {
                assert_eq!(tab.id, TAB, "{context}");
            }
            if rejected || held(replay) {
                assert_eq!(catalog.version, before.version, "{context}");
                assert_eq!(tabs, original, "{context}");
            }
            let reserved = [
                held(closed_tab).then_some(primary.as_str()),
                held(closed_pane).then_some(pane),
            ];
            assert_reserved(&host, &catalog, reserved, &context);
        }
    }
}

fn restore_pane(host: &Host, command: &ApiRequest) -> RestoreReceipt {
    let [receipt] = fixture::read_records::<RestoreReceipt>(fixture::send(&host.socket, command))
        .unwrap()
        .try_into()
        .expect("one targeted Undo reply");
    receipt
}

fn assert_reserved(host: &Host, catalog: &Catalog, expected: [Option<&str>; 2], context: &str) {
    let processes = host.run(&["terminals"]);
    let mut hidden: Vec<_> = processes
        .lines()
        .skip(1)
        .map(|row| row.split_whitespace().next().unwrap())
        .filter(|name| catalog.process(name).is_none())
        .collect();
    let mut reserved: Vec<_> = expected.into_iter().flatten().collect();
    hidden.sort_unstable();
    reserved.sort_unstable();
    assert_eq!(hidden, reserved, "{context}");
}

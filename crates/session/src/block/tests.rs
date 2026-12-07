use crate::{
    BlockId, BlockRegistry, BootId, CloseGroup, CloseId, NewTerminal, Presence, ProcessId,
    ProcessRef, SessionId, SessionScope, StartConflict, TerminalBinding,
};

use std::collections::BTreeSet;
use std::error::Error;
use std::num::NonZeroU128;
use std::sync::mpsc;

fn terminal(name: &str, block: BlockId, process: ProcessId) -> TerminalBinding {
    TerminalBinding {
        name: name.to_owned(),
        process: ProcessRef {
            boot: BootId(NonZeroU128::MIN),
            block,
            process,
        },
    }
}

fn unplaced(binding: &TerminalBinding) -> NewTerminal {
    NewTerminal {
        binding: binding.clone(),
        scope: SessionScope::Ungrouped,
        label: None,
        after: None,
    }
}

#[test]
fn duplicate_keys_and_name_reuse_do_not_redirect_a_viewer() {
    let mut blocks = BlockRegistry::<_, ()>::new(BootId(NonZeroU128::MIN));
    let first = ProcessId(NonZeroU128::MIN);
    let second = ProcessId(NonZeroU128::new(2).unwrap());
    let a = BlockId(first.0);
    let b = BlockId(second.0);
    let old = terminal("pane", a, first);
    let new = terminal("pane", b, second);
    blocks.check_start(&new).unwrap();
    blocks.insert_terminal(unplaced(&old), 1).unwrap();
    for duplicate in [
        terminal("other", a, second),
        terminal("other", b, first),
        new.clone(),
    ] {
        let reason = blocks.check_start(&duplicate).unwrap_err();
        assert_eq!(blocks.insert_terminal(unplaced(&duplicate), 2), Err(reason));
    }
    assert_eq!(blocks.remove(old.process).map(|entry| entry.value), Some(1));
    blocks.insert_terminal(unplaced(&new), 3).unwrap();
    assert_eq!(blocks.remove(old.process).map(|entry| entry.value), None);
    assert_eq!(
        blocks
            .named("pane")
            .map(|entry| entry.binding.process.block),
        Some(b)
    );
    assert_eq!(blocks.resolve(old.process).map(|entry| &entry.value), None);
    assert_eq!(
        blocks.resolve(new.process).map(|entry| &entry.value),
        Some(&3)
    );
    assert!(blocks.named("other").is_none());
}

#[test]
fn an_unpublished_process_cannot_replace_a_terminal_or_cross_a_restart() {
    let id = NonZeroU128::MIN;
    let mut terminals = BlockRegistry::<_, ()>::new(BootId(id));
    let block = BlockId(id);
    let old = terminal("main", block, ProcessId(id));
    terminals.check_start(&old).unwrap();
    assert!(terminals.is_empty());
    let second = ProcessId(NonZeroU128::new(2).unwrap());
    let new = terminal("main", block, second);
    terminals.insert_terminal(unplaced(&new), 2).unwrap();
    terminals.insert_terminal(unplaced(&old), 1).unwrap_err();
    assert_eq!(
        terminals.resolve(old.process).map(|entry| &entry.value),
        None
    );
    assert_eq!(terminals.remove(old.process).map(|entry| entry.value), None);
    let mut other_boot = new.clone();
    other_boot.process.boot = BootId(second.0);
    assert_eq!(
        terminals
            .remove(other_boot.process)
            .map(|entry| entry.value),
        None
    );
    assert_eq!(
        terminals.resolve(new.process).map(|entry| &entry.value),
        Some(&2)
    );
    assert_eq!(
        terminals.remove(new.process).map(|entry| entry.value),
        Some(2)
    );
    terminals
        .insert_terminal(unplaced(&other_boot), 3)
        .unwrap_err();
    assert!(terminals.is_empty());
}

#[test]
fn moving_a_block_preserves_both_processes_and_their_independent_owners() {
    let mut blocks = BlockRegistry::<_, ()>::new(BootId(NonZeroU128::MIN));
    let a = NonZeroU128::MIN;
    let b = NonZeroU128::new(2).unwrap();
    let main = terminal("pane", BlockId(a), ProcessId(a));
    let side = terminal("other", BlockId(b), ProcessId(b));
    blocks.insert_terminal(unplaced(&main), 42).unwrap();
    blocks.insert_terminal(unplaced(&side), 7).unwrap();
    let address = main.process;
    let other = side.process;
    let first = SessionId(NonZeroU128::MIN);
    let second = SessionId(NonZeroU128::new(2).unwrap());
    blocks.place(other.block, SessionScope::Named(first));
    for owner in [Some(first), Some(second), Some(first), None] {
        blocks.place(address.block, owner.into());
        assert_eq!(blocks.scope(address.block), Some(owner.into()));
        assert_eq!(blocks.resolve(address).map(|entry| &entry.value), Some(&42));
        assert_eq!(blocks.scope(other.block), Some(SessionScope::Named(first)));
        assert_eq!(blocks.resolve(other).map(|entry| &entry.value), Some(&7));
    }
    assert_eq!(blocks.terminal(address.block).unwrap().binding, main);
    assert_eq!(blocks.remove(address).map(|entry| entry.value), Some(42));
    assert!(blocks.terminal(address.block).is_none());
    assert_eq!(blocks.scope(address.block), None);
    assert_eq!(blocks.resolve(address).map(|entry| &entry.value), None);
    assert_eq!(blocks.remove(other).map(|entry| entry.value), Some(7));
    assert!(blocks.is_empty());
}

#[test]
fn a_service_and_terminal_cannot_claim_each_others_id() {
    let one = NonZeroU128::MIN;
    let id = BlockId(one);
    let mut blocks = BlockRegistry::new(BootId(one));
    let owner = SessionId(one);
    blocks
        .insert_service(id, SessionScope::Named(owner), 42)
        .unwrap();
    let shell = terminal("shell", id, ProcessId(one));
    assert_eq!(
        blocks.insert_terminal(unplaced(&shell), 7),
        Err(StartConflict::Block)
    );
    assert_eq!(blocks.scope(id), Some(SessionScope::Named(owner)));
    assert_eq!(blocks.terminal_count(), 0);
    assert_eq!(blocks.remove_service(id), Some(42));
    blocks.insert_terminal(unplaced(&shell), 7).unwrap();
    let address = shell.process;
    blocks
        .insert_service(id, SessionScope::Ungrouped, 43)
        .unwrap_err();
    assert_eq!(blocks.remove_service(id), None);
    assert_eq!(blocks.resolve(address).map(|entry| &entry.value), Some(&7));
    assert_eq!(blocks.services().count(), 0);
}

#[test]
fn a_nonvisual_service_runs_before_and_after_placement() -> Result<(), Box<dyn Error>> {
    let mut blocks = BlockRegistry::<(), _>::new(BootId(NonZeroU128::MIN));
    let id = BlockId(NonZeroU128::MIN);
    let owner = SessionId(NonZeroU128::MIN);
    let (sender, receiver) = mpsc::channel();
    blocks.insert_service(id, SessionScope::Ungrouped, sender)?;
    blocks.service(id).unwrap().value.send(1)?;
    blocks.place(id, SessionScope::Named(owner));
    blocks.service(id).unwrap().value.send(2)?;
    blocks.place(id, SessionScope::Ungrouped);
    blocks.service(id).unwrap().value.send(3)?;
    drop(blocks.remove_service(id));
    assert_eq!(receiver.into_iter().collect::<Vec<_>>(), [1, 2, 3]);
    Ok(())
}

fn group(name: &str) -> CloseGroup {
    let key = NonZeroU128::MIN;
    match name {
        "windows" => CloseGroup::Windows(CloseId(key)),
        "panes" => CloseGroup::Panes(CloseId(key)),
        "session" => CloseGroup::Session(SessionId(key)),
        _ => panic!("unknown group {name}"),
    }
}

#[test]
fn lean_terminal_presence() {
    let host = BootId(NonZeroU128::MIN);
    let block = BlockId(host.0);
    let live = terminal("build", block, ProcessId(host.0));
    let stale = ProcessRef {
        process: ProcessId(NonZeroU128::new(2).unwrap()),
        ..live.process
    };
    for path in include_str!("../../tests/fixtures/presence.tsv").lines() {
        let mut blocks = BlockRegistry::<_, ()>::new(host);
        blocks.insert_terminal(unplaced(&live), 1).unwrap();
        for event in path.split('\t') {
            let mut fields = event.split_whitespace();
            let action = fields.next().unwrap();
            let accepted = match action {
                "exit" => blocks.remove(live.process).is_some(),
                "stale-exit" => blocks.remove(stale).is_some(),
                "close" => blocks.close(block).is_some(),
                _ => {
                    let (action, owner) = action.split_once('-').unwrap();
                    let owner = group(owner);
                    match action {
                        "hold" => blocks.hold(owner, &BTreeSet::from([block])).is_ok(),
                        "restore" => blocks.restore(owner) == [block],
                        "expire" => blocks.expire(owner) == [block],
                        _ => panic!("unknown event {action}"),
                    }
                }
            };
            assert_eq!(
                accepted,
                fields.next().unwrap().parse::<bool>().unwrap(),
                "{path}"
            );
            let expected = fields.next().unwrap();
            let presence = match expected {
                "exited" => None,
                "listed" => Some(Presence::Listed),
                "closing" => Some(Presence::Closing),
                name => Some(Presence::Held(group(name))),
            };
            assert_eq!(
                blocks.resolve(live.process).map(|entry| entry.presence),
                presence,
                "{path}"
            );
            assert_eq!(
                blocks.listed().count(),
                usize::from(expected == "listed"),
                "{path}"
            );
            assert_eq!(
                blocks.check_start(&live).is_ok(),
                expected == "exited",
                "{path}"
            );
            assert!(fields.next().is_none());
        }
    }
}

#[test]
fn a_failed_group_close_keeps_the_other_terminals_listed_and_in_order() {
    let mut blocks = BlockRegistry::<_, ()>::new(BootId(NonZeroU128::MIN));
    let [a, b, c, d] = [1, 2, 3, 4].map(|n| {
        let id = NonZeroU128::new(n).unwrap();
        terminal(&n.to_string(), BlockId(id), ProcessId(id))
    });
    for pane in [&a, &b, &c] {
        blocks.insert_terminal(unplaced(pane), ()).unwrap();
    }
    let pair = BTreeSet::from([a.process.block, b.process.block]);
    blocks
        .hold(group("panes"), &BTreeSet::from([b.process.block]))
        .unwrap();
    assert!(blocks.hold(group("windows"), &pair).is_err());
    let mut split = unplaced(&d);
    split.after = Some(a.process.block);
    blocks.insert_terminal(split, ()).unwrap();
    let order = |blocks: &BlockRegistry<(), ()>| {
        blocks
            .listed()
            .map(|pane| pane.binding.process)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&blocks), [a.process, d.process, c.process]);
    assert_eq!(blocks.restore(group("panes")), [b.process.block]);
    assert_eq!(order(&blocks), [a.process, b.process, d.process, c.process]);
}

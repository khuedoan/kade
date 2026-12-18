use crate::fixture::{self, HOST, Host};

use kade_client::api::request_id;
use kade_protocol::api::catalog::{Catalog, CatalogVersion, PlacementReceipt};
use kade_protocol::api::framing::COMMAND;
use kade_protocol::api::request::{ApiRequest, BlockRequest, ClientRequest, WindowRequest};
use kade_protocol::api::session::{CloseTarget, SessionCreateReceipt, SessionView, UndoSelector};
use kade_protocol::api::window::{
    MoveDestination, MoveFocus, MoveSource, MoveSplit, PanePlacement, SplitAxis, SplitPolicy,
    SplitRatio, SplitResize, SplitSide, TiledLayout, WindowLayout, WindowView,
};
use kade_protocol::terminal::AttachMode;
use kade_protocol::{CloseId, WindowId, frame};
use serde_json::{self, Value, json};
use std::num::NonZeroU128;
use std::path::Path;
use std::process::Command;
use std::{fs, slice};

const DESTINATION: WindowId =
    WindowId(NonZeroU128::new(0x1234_5678_1234_5678_1234_5678_1234_5678).unwrap());
const SOURCE: WindowId =
    WindowId(NonZeroU128::new(0x1234_5678_1234_5678_1234_5678_1234_5679).unwrap());
pub(super) const CLOSED: CloseId = CloseId(NonZeroU128::MIN);

#[test]
fn the_catalog_predicts_the_hosts_next_split() {
    for (balance, expected) in [
        (false, SplitPolicy::AnchorOnly),
        (true, SplitPolicy::AutoBalance),
    ] {
        let runtime = fixture::private_runtime();
        let directory = runtime.path().join("config/kade");
        fs::create_dir_all(&directory).expect("test configuration directory");
        fs::write(
            directory.join("config.lua"),
            format!("return {{ workspace = {{ auto_balance_splits = {balance} }} }}"),
        )
        .expect("split policy");

        let host = Host::start(runtime);
        let (catalog, _) = fixture::observe(&host.socket)();
        assert_eq!(catalog.split_policy, expected);
        let created = host.tab(&fixture::new_tab(DESTINATION));
        let mut after = host.name(created.layout.blocks[0]);
        for next in ["second", "third"] {
            let tab = host.tab(&fixture::split(
                DESTINATION,
                next,
                host.process(&after),
                SplitAxis::Horizontal,
            ));
            after = next.into();
            let TiledLayout::Split { equal, ratio, .. } = tab.layout.tree else {
                panic!("missing split");
            };
            assert_eq!(equal, balance);
            assert_eq!(
                ratio.percent(),
                if balance && next == "third" { 33 } else { 50 }
            );
        }
    }
}

#[test]
fn cli_uses_the_current_panes_live_tab_and_session() {
    let host = Host::new();
    let session: SessionCreateReceipt = host.json(&["session", "new", "Review"]);
    let original: WindowView = host.json(&["window", "new", "--session", "Review"]);

    let renamed = host
        .command()
        .env("KADE_BLOCK", original.focus.focused_block_id.to_string())
        .args(["session", "rename", "--current", "Fix build logs"])
        .output()
        .unwrap();

    assert!(renamed.status.success(), "{renamed:?}");
    let renamed: SessionView = serde_json::from_slice(&renamed.stdout).unwrap();
    assert_eq!(renamed.id, session.id);
    assert_eq!(renamed.name, "Fix build logs");

    let in_pane = |args: &[&str]| -> WindowView {
        let output = host
            .command()
            .env("KADE_BLOCK", original.focus.focused_block_id.to_string())
            .args(args)
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );

        serde_json::from_slice(&output.stdout).unwrap()
    };

    let split = in_pane(&["window", "split"]);
    assert_eq!(split.id, original.id);
    assert_eq!(split.layout.blocks.len(), 2);
    assert!(split.layout.blocks.contains(&original.layout.blocks[0]));

    let new = in_pane(&["window", "new"]);
    assert_eq!(new.session, Some(session.id));
    assert_eq!(in_pane(&["window", "new", "--no-session"]).session, None);

    let explicit: SessionCreateReceipt = host.json(&["session", "new", "Build"]);
    let named = in_pane(&["window", "new", "--session", "Build"]);
    assert_eq!(named.session, Some(explicit.id));

    host.run(&["window", "session", "--none", &original.id.to_string()]);
    assert_eq!(in_pane(&["window", "new"]).session, None);
}

pub(super) fn shared(name: &str, panes: &[&str], layout: TiledLayout) -> WindowLayout<String> {
    WindowLayout {
        name: name.into(),
        blocks: panes.iter().map(|pane| (*pane).into()).collect(),
        tree: layout,
        automatic_name: false,
        floating: Vec::new(),
    }
}

pub(super) fn pid(socket: &Path, name: &str) -> String {
    fixture::run(socket, &["terminals"])
        .lines()
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next()? == name).then(|| fields.next().unwrap().into())
        })
        .unwrap()
}

#[test]
fn cli_moves_tabs_and_edits_live_pane_layouts() {
    let host = Host::new();
    let command = |args: &[&str]| host.run(args);
    let list = || {
        command(&["window", "list"])
            .lines()
            .map(|line| serde_json::from_str::<WindowView>(line).unwrap())
            .collect::<Vec<_>>()
    };
    let order = || list().into_iter().map(|tab| tab.id).collect::<Vec<_>>();

    let source: WindowView = serde_json::from_str(&command(&["window", "new"])).unwrap();
    let destination: WindowView = serde_json::from_str(&command(&["window", "new"])).unwrap();
    let from = &source.id.to_string();
    let to = &destination.id.to_string();
    let moving = &host.name(source.layout.blocks[0]);
    let first = &host.name(destination.layout.blocks[0]);
    let original_pid = pid(&host.socket, moving);
    assert_eq!(order(), [source.id, destination.id]);

    assert_eq!(command(&["window", "move", to, "--before", from]), "");
    assert_eq!(order(), [destination.id, source.id]);
    assert_eq!(command(&["window", "move", to]), "");
    assert_eq!(order(), [source.id, destination.id]);

    let split: WindowView =
        serde_json::from_str(&command(&["window", "split", to, first, "right"])).unwrap();
    let second = &host.name(split.layout.blocks[1]);
    let layout = || serde_json::to_value(&list()[1].layout.tree).unwrap();

    assert_eq!(command(&["window", "resize", to, second, "-10"]), "");
    assert_eq!(layout()["r"], 0.6);
    assert_eq!(
        command(&["window", "resize-divider", to, first, second, "95"]),
        ""
    );
    assert_eq!(layout()["r"], 0.95);

    assert_eq!(command(&["block", "swap", to, first, second]), "");
    assert_eq!(
        layout(),
        json!({"k":"s","d":"x","r":0.95,"a":{"k":"p","i":1},"b":{"k":"p","i":0}})
    );

    assert_eq!(command(&["window", "balance", to]), "");
    assert_eq!(layout()["r"], 0.5);

    let moved: PlacementReceipt = serde_json::from_str(&command(&[
        "block", "move", moving, from, to, "down", "--after", second,
    ]))
    .unwrap();
    assert_eq!(&moved.terminal.name, moving);
    assert_eq!(moved.destination.id, destination.id);
    assert_eq!(order(), [destination.id]);

    let tab = list().pop().unwrap();
    assert_eq!(
        tab.layout.blocks,
        [
            split.layout.blocks[0],
            split.layout.blocks[1],
            source.layout.blocks[0]
        ]
    );
    assert_eq!(tab.layout.tree, moved.destination.layout.tree);
    assert_eq!(
        serde_json::to_value(tab.layout.tree).unwrap(),
        json!({
            "k":"s","d":"x","r":0.5,"e":true,
            "a":{"k":"s","d":"y","r":0.5,"e":true,"a":{"k":"p","i":1},"b":{"k":"p","i":2}},
            "b":{"k":"p","i":0}
        })
    );
    assert_eq!(pid(&host.socket, moving), original_pid);
}

#[test]
fn tabs_keep_their_identity_and_order_as_shells_exit() {
    let host = Host::new();
    let mut updates = fixture::observe(&host.socket);
    let (initial, tabs) = updates();
    assert_eq!(tabs.len(), 0);

    let version = Command::new(HOST).arg("--version").output().unwrap();
    let version = String::from_utf8(version.stdout).unwrap();
    assert_eq!(
        initial.host_build.version,
        version.split_whitespace().nth(1).unwrap()
    );

    let second = fixture::detached_shell(&host.socket);
    updates();

    let split = TiledLayout::join(
        SplitAxis::Vertical,
        SplitRatio::from_percent(50).unwrap(),
        false,
        TiledLayout::Pane { pane: 0 },
        TiledLayout::Pane { pane: 1 },
    );
    let tab = shared("Work", &[&second, "main"], split);
    let saved = host.tab(&ApiRequest::Window(WindowRequest::Create {
        id: SOURCE,
        layout: tab.clone().map_blocks(|name| host.process(&name)),
        before: None,
    }));
    assert_eq!(host.json::<WindowView>(&["window", "list"]), saved);
    assert_eq!(saved.layout, tab.map_blocks(|name| host.blocks([&name])[0]));
    let (next, first) = updates();
    assert!(next.version.revision > initial.version.revision);
    assert_eq!(first[0], saved);
    let id = first[0].id;

    let other = host.tab(&fixture::new_tab(DESTINATION));
    let (_, ordered) = updates();
    let mut previous = first[0].clone();
    previous.focus.is_active = false;
    assert_eq!(ordered[0], previous);
    assert_eq!(ordered[1], other);
    assert!(other.focus.is_active);

    host.run(&[
        "window",
        "move",
        &ordered[1].id.to_string(),
        "--before",
        &id.to_string(),
    ]);
    let (_, mut reordered) = updates();
    reordered.reverse();
    assert_eq!(reordered, ordered);

    host.run(&["window", "close", &other.id.to_string()]);
    assert_eq!(updates().1, first);

    host.run(&["send", "--submit", &second, "exit"]);
    let (_, reduced) = updates();
    assert_eq!(reduced.len(), 1);
    assert_eq!(reduced[0].id, id);
    assert_eq!(
        reduced[0].layout,
        shared("Work", &["main"], TiledLayout::Pane { pane: 0 })
            .map_blocks(|name| host.blocks([&name])[0])
    );
}

#[test]
fn detach_moves_a_running_pane_once_for_both_observers() {
    let host = Host::new();
    host.run(&["session", "new", "Build"]);
    let source: WindowView = host.json(&["window", "new", "--session", "Build"]);
    let detach = |pane: &str| {
        ApiRequest::Block(BlockRequest::Move {
            focus: MoveFocus::Follow,
            request_id: request_id(),
            pane: host.process(pane),
            from: MoveSource::Window(source.id),
            to: MoveDestination::NewWindow { id: DESTINATION },
        })
    };
    host.reject(&detach(&host.name(source.layout.blocks[0])));

    host.tab(&fixture::split(
        source.id,
        "compiler",
        host.process(&host.name(source.layout.blocks[0])),
        SplitAxis::Vertical,
    ));
    let original = pid(&host.socket, "compiler");

    let mut first = fixture::observe(&host.socket);
    let mut second = fixture::observe(&host.socket);
    let (before, _) = first();
    second();

    let destination = host.tab(&detach("compiler"));
    assert_eq!(destination.session, source.session);
    assert_eq!(destination.layout.blocks, host.blocks(["compiler"]));

    let (after, tabs) = first();
    assert_eq!(after.version.revision, before.version.revision + 1);
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0].layout.blocks, source.layout.blocks);
    assert_eq!(tabs[1].id, DESTINATION);
    assert_eq!(second().1, tabs);

    assert_eq!(host.tab(&detach("compiler")), destination);
    host.reject(&detach(&host.name(source.layout.blocks[0])));
    assert_eq!(
        fixture::observe(&host.socket)().0.version.revision,
        after.version.revision
    );
    assert_eq!(pid(&host.socket, "compiler"), original);
}

type Updates = dyn FnMut() -> (Catalog, Vec<WindowView>);

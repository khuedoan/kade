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

    assert_eq!(command(&["block", "swap", first, second]), "");
    assert_eq!(
        layout(),
        json!({"k":"s","d":"x","r":0.95,"a":{"k":"p","i":0},"b":{"k":"p","i":1}})
    );

    assert_eq!(command(&["window", "balance", to]), "");
    assert_eq!(layout()["r"], 0.5);

    let moved: PlacementReceipt = serde_json::from_str(&command(&[
        "block", "move", moving, from, to, "down", "--anchor", second,
    ]))
    .unwrap();
    assert_eq!(&moved.terminal.name, moving);
    assert_eq!(moved.destination.id, destination.id);
    assert_eq!(order(), [destination.id]);

    let tab = list().pop().unwrap();
    assert_eq!(
        tab.layout.blocks,
        [
            split.layout.blocks[1],
            split.layout.blocks[0],
            source.layout.blocks[0]
        ]
    );
    assert_eq!(tab.layout.tree, moved.destination.layout.tree);
    assert_eq!(
        serde_json::to_value(tab.layout.tree).unwrap(),
        json!({
            "k":"s","d":"x","r":0.5,"e":true,
            "a":{"k":"s","d":"y","r":0.5,"e":true,"a":{"k":"p","i":0},"b":{"k":"p","i":2}},
            "b":{"k":"p","i":1}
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

fn layout_receipt(host: &Host, request: &Value) -> Result<CatalogVersion, String> {
    let stream = host.open(COMMAND, &serde_json::to_vec(request).unwrap());
    let [version] = fixture::read_records(stream)?.try_into().unwrap();
    Ok(version)
}

#[test]
fn dropping_a_pane_is_one_shared_edit_and_keeps_both_shells() {
    let host = Host::new();
    let mut updates = fixture::observe(&host.socket);
    updates();
    let tab = create_split_tab(&host, &mut updates);
    let first = &host.name(tab.layout.blocks[0]);
    let second = &host.name(tab.layout.blocks[1]);
    let original = [pid(&host.socket, first), pid(&host.socket, second)];

    let request = |target: kade_protocol::ProcessRef, placement: &str| {
        let command = json!({
            "op": "window.arrange", "id": DESTINATION,
            "pane": host.process(second), "target": target, "placement": placement,
        });
        layout_receipt(&host, &command)
    };

    let before = fixture::observe(&host.socket)().0;
    let version = request(host.process(first), "left").unwrap();
    let (after, tabs) = updates();

    assert_eq!(version.revision, before.version.revision + 1);
    assert_eq!(version.revision, after.version.revision);
    assert_eq!(version.epoch, after.version.epoch);
    assert_eq!(tabs[0].layout.blocks, tab.layout.blocks);
    assert_eq!(
        serde_json::to_value(&tabs[0].layout.tree).unwrap(),
        json!({"k":"s","d":"x","r":0.5,"e":true,"a":{"k":"p","i":1},"b":{"k":"p","i":0}})
    );

    request(host.process(second), "swap").unwrap_err();
    request(fixture::stale_process(), "right").unwrap_err();
    assert_eq!(
        fixture::observe(&host.socket)().0.version.revision,
        version.revision
    );
    assert_eq!(
        [pid(&host.socket, first), pid(&host.socket, second)],
        original
    );
}

#[test]
fn dragging_across_a_hidden_branch_keeps_the_visible_divider() {
    use kade_protocol::api::window::{FloatingBounds, FloatingEdit};

    let host = Host::new();
    let mut updates = fixture::observe(&host.socket);
    updates();
    let split = create_split_tab(&host, &mut updates);
    let first = &host.name(split.layout.blocks[0]);
    let second = &host.name(split.layout.blocks[1]);

    resize_tab(
        &host,
        &mut updates,
        SplitResize::Divider {
            first: host.process(first),
            second: host.process(second),
            ratio: SplitRatio::from_percent(70).unwrap(),
        },
        70,
    );

    let tab = host.tab(&fixture::split(
        DESTINATION,
        "overlay",
        host.process(second),
        SplitAxis::Horizontal,
    ));
    assert_eq!(updates().1, [tab]);

    host.edit(&ApiRequest::Window(WindowRequest::Layer {
        id: DESTINATION,
        edit: FloatingEdit::Float {
            pane: host.process("overlay"),
            bounds: FloatingBounds {
                x: 20,
                y: 10,
                width: 310,
                height: 190,
            },
        },
    }));

    let (before, tabs) = updates();
    let [mut expected]: [_; 1] = tabs.try_into().unwrap();
    let place = |placement: &str| {
        layout_receipt(
            &host,
            &json!({
                "op": "window.arrange", "id": DESTINATION, "pane": host.process(first),
                "target": host.process(second), "placement": placement,
            }),
        )
    };

    place("above").unwrap_err();
    assert_eq!(
        fixture::observe(&host.socket)().0.version.revision,
        before.version.revision
    );

    let receipt = place("below").unwrap();
    let (after, tabs) = updates();
    assert_eq!(receipt.revision, before.version.revision + 1);
    assert_eq!(after.version.revision, receipt.revision);
    expected.layout.tree.swap_panes(0, 1);
    assert_eq!(tabs, [expected]);
}

#[test]
fn window_arrange_rejects_crossing_a_floating_group_without_changing_the_layout() {
    let host = Host::new();
    let mut updates = fixture::observe(&host.socket);
    updates();
    let tab = create_split_tab(&host, &mut updates);
    let docked = &host.name(tab.layout.blocks[0]);
    let floating = &host.name(tab.layout.blocks[1]);

    layout_receipt(
        &host,
        &json!({
            "op": "window.layer", "id": DESTINATION,
            "edit": {"mode": "float", "pane": host.process(floating),
                "bounds": {"x": 20, "y": 20, "w": 640, "h": 480}}
        }),
    )
    .unwrap();
    let (before, tabs) = updates();
    let error = layout_receipt(
        &host,
        &json!({
            "op": "window.arrange", "id": DESTINATION, "pane": host.process(docked),
            "target": host.process(floating), "placement": "swap"
        }),
    )
    .unwrap_err();
    assert!(error.contains("Cannot place"), "{error}");
    let (after, actual) = fixture::observe(&host.socket)();
    assert_eq!(after.version, before.version);
    assert_eq!(actual, tabs);
}

#[test]
fn resizing_from_the_top_left_publishes_one_complete_rectangle() {
    use kade_protocol::api::window::{FloatingBounds, FloatingEdit};
    use rusqlite::Connection;

    let host = Host::persistent();
    let mut updates = fixture::observe(&host.socket);
    updates();
    let tab = create_split_tab(&host, &mut updates);
    let pane = &host.name(tab.layout.blocks[1]);

    host.edit(&ApiRequest::Window(WindowRequest::Layer {
        id: DESTINATION,
        edit: FloatingEdit::Float {
            pane: host.process(pane),
            bounds: FloatingBounds {
                x: 220,
                y: 130,
                width: 460,
                height: 310,
            },
        },
    }));
    let (before, original) = updates();

    let set = |width| {
        layout_receipt(
            &host,
            &json!({
                "op": "window.layer", "id": DESTINATION,
                "edit": {"mode": "bounds", "pane": host.process(pane),
                    "bounds": { "x": 100, "y": 40, "w": width, "h": 400 }},
            }),
        )
    };
    set(0).unwrap_err();

    let db = Connection::open(host.path("kade/resume.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_drag BEFORE UPDATE OF snapshot ON workspaces
         BEGIN SELECT RAISE(ABORT, 'failed corner resize'); END;",
    )
    .unwrap();

    let error = set(580).unwrap_err();
    assert!(error.contains("failed corner resize"), "{error}");
    let (unchanged, tabs) = fixture::observe(&host.socket)();
    assert_eq!(unchanged.version.revision, before.version.revision);
    assert_eq!(tabs, original);
    db.execute_batch("DROP TRIGGER reject_drag").unwrap();

    let saved = set(580).unwrap();
    let (after, tabs) = updates();
    assert_eq!(saved.revision, before.version.revision + 1);
    assert_eq!(saved.revision, after.version.revision);
    assert_eq!(saved.epoch, after.version.epoch);
    assert_eq!(
        tabs[0].layout.floating[0].bounds,
        FloatingBounds {
            x: 100,
            y: 40,
            width: 580,
            height: 400
        }
    );

    assert_eq!(set(580).unwrap().revision, saved.revision);

    let dock = layout_receipt(
        &host,
        &json!({
            "op": "window.layer", "id": DESTINATION,
            "edit": {"mode": "dock", "pane": host.process(pane)},
        }),
    )
    .unwrap();
    assert_eq!(dock.revision, saved.revision + 1);
    assert_eq!(set(640).unwrap().revision, dock.revision);

    assert_eq!(updates().1, [tab]);
}

#[test]
fn a_resize_returns_its_catalog_version_even_if_the_value_is_unchanged() {
    let host = Host::new();
    let mut updates = fixture::observe(&host.socket);
    updates();
    let tab = create_split_tab(&host, &mut updates);

    let request = json!({
        "op": "window.resize", "id": DESTINATION, "resize": {
            "mode": "divider", "first": host.process(&host.name(tab.layout.blocks[0])), "second": host.process(&host.name(tab.layout.blocks[1])), "ratio": 0.62,
        },
    });
    let resize = || layout_receipt(&host, &request).unwrap();

    let first = resize();
    let (catalog, _) = updates();
    assert_eq!(first.epoch, catalog.version.epoch);
    assert_eq!(first.revision, catalog.version.revision);
    assert_eq!(resize().revision, first.revision);
}

fn create_split_tab(host: &Host, updates: &mut Updates) -> WindowView {
    let create = fixture::new_tab(DESTINATION);
    let created = host.tab(&create);
    assert_eq!(created.id, DESTINATION);
    assert!(created.layout.automatic_name);

    let pane = &host.name(created.layout.blocks[0]);
    let (catalog, tabs) = updates();
    assert!(catalog.terminals.iter().any(|entry| entry.name == *pane));
    assert_eq!(tabs.as_slice(), slice::from_ref(&created));

    let name = &created.layout.name;
    let detached = shared(name, &["main"], TiledLayout::Pane { pane: 0 });
    host.reject(&ApiRequest::Window(WindowRequest::Create {
        id: created.id,
        layout: detached.map_blocks(|name| host.process(&name)),
        before: None,
    }));
    assert_eq!(host.tab(&create), created);

    let split = fixture::split(
        DESTINATION,
        "new-split",
        host.process(pane),
        SplitAxis::Vertical,
    );
    let tab = host.tab(&split);
    let (catalog, tabs) = updates();
    assert!(
        catalog
            .terminals
            .iter()
            .any(|entry| entry.name == "new-split")
    );
    assert_eq!(tabs.as_slice(), slice::from_ref(&tab));
    assert_eq!(tab.layout.blocks, host.blocks([pane, "new-split"]));
    assert_eq!(
        serde_json::to_value(&tab.layout.tree).unwrap(),
        json!({"k":"s","d":"y","r":0.5,"e":true,"a":{"k":"p","i":0},"b":{"k":"p","i":1}})
    );
    assert_eq!(host.tab(&split), tab);

    tab
}

fn resize_tab(host: &Host, updates: &mut Updates, resize: SplitResize, ratio: u32) -> WindowView {
    host.edit(&ApiRequest::Window(WindowRequest::Resize {
        id: DESTINATION,
        resize,
    }));

    let [tab]: [_; 1] = updates().1.try_into().expect("one destination tab");
    assert_eq!(tab.id, DESTINATION);
    assert!(
        matches!(tab.layout.tree, TiledLayout::Split { ratio: share, .. } if share.percent() == ratio)
    );

    tab
}

fn rename_and_restore(host: &Host, updates: &mut Updates, split: &WindowView) {
    let pane = &host.name(split.layout.blocks[0]);
    let resized = resize_tab(
        host,
        updates,
        SplitResize::Pane {
            pane: host.process("new-split"),
            amount: 5,
        },
        45,
    );
    assert_eq!(resized.layout.blocks, split.layout.blocks);

    let mut expected = resize_tab(
        host,
        updates,
        SplitResize::Divider {
            first: host.process(pane),
            second: host.process("new-split"),
            ratio: SplitRatio::from_percent(64).unwrap(),
        },
        64,
    );

    for name in [split.layout.name.as_str(), "Renamed"] {
        host.edit(&ApiRequest::Window(WindowRequest::Rename {
            id: DESTINATION,
            name: Some(name.into()),
        }));

        expected.layout.name = name.into();
        expected.layout.automatic_name = false;
        assert_eq!(updates().1.as_slice(), slice::from_ref(&expected));
    }

    let original = pid(&host.socket, pane);
    host.edit(&fixture::close_tab(&host.socket, DESTINATION));
    let (catalog, hidden) = updates();
    assert!(catalog.terminals.iter().all(|entry| entry.name != *pane));
    assert_eq!(hidden.len(), 0);
    assert!(fixture::alive(&original));

    assert_eq!(
        host.tab(&fixture::resolve_undo(host, None, UndoSelector::Window(DESTINATION)).unwrap()),
        expected
    );
    assert_eq!(updates().1, [expected]);
    assert_eq!(pid(&host.socket, pane), original);
}

fn move_attached_pane(host: &Host, updates: &mut Updates, pane: &str) -> (String, String) {
    let source = host.tab(&fixture::new_tab(SOURCE));
    let (before, _) = updates();
    let moving = host.name(source.layout.blocks[0]);
    let moving_pid = pid(&host.socket, &moving);
    let mut existing = host.attach(AttachMode::Plain, &moving);
    assert_eq!(frame::read_frame(&mut existing).unwrap().0, b'o');

    let move_pane = |after: kade_protocol::ProcessRef| {
        ApiRequest::Block(BlockRequest::Move {
            focus: MoveFocus::Follow,
            request_id: request_id(),
            pane: host.process(&moving),
            from: MoveSource::Window(SOURCE),
            to: MoveDestination::Split(MoveSplit {
                id: DESTINATION,
                anchor: Some(after.into()),
                axis: SplitAxis::Horizontal,
                side: SplitSide::After,
                ratio: None,
            }),
        })
    };

    host.reject(&move_pane(fixture::stale_process()));
    let moved = host.tab(&move_pane(host.process("new-split")));
    assert_eq!(
        moved.layout.blocks,
        host.blocks([pane, "new-split", &moving])
    );

    let (after, tabs) = updates();
    assert_eq!(after.terminals, before.terminals);
    assert_eq!(after.version.revision, before.version.revision + 1);
    assert_eq!(moved.id, DESTINATION);
    assert_eq!(tabs.as_slice(), slice::from_ref(&moved));
    assert_eq!(host.tab(&move_pane(host.process("new-split"))), moved);
    assert_eq!(pid(&host.socket, &moving), moving_pid);

    let marker = host.path("moved-pid");
    frame::write_frame(
        &mut existing,
        b'i',
        format!("echo $$ > '{}'\r", marker.display()).as_bytes(),
    )
    .unwrap();

    let attached_pid = fixture::wait_for("moved shell wrote its PID", || {
        let text = fs::read_to_string(&marker).ok()?;
        text.ends_with('\n').then_some(text)
    });
    assert_eq!(attached_pid.trim(), moving_pid);

    (moving, moving_pid)
}

#[test]
fn hosted_tab_edits_preserve_shells_attachments_and_split_geometry() {
    let host = Host::new();
    let mut updates = fixture::observe(&host.socket);
    updates();
    let split = create_split_tab(&host, &mut updates);
    rename_and_restore(&host, &mut updates, &split);

    let pane = &host.name(split.layout.blocks[0]);
    let (moving, moving_pid) = move_attached_pane(&host, &mut updates, pane);
    let expected_panes = host.blocks([pane, "new-split", &moving]);

    let close = ApiRequest::Window(WindowRequest::CloseBlocks {
        at: host.version(),
        client: None,
        source: DESTINATION,
        terminals: vec![host.process(&moving)],
        close: CLOSED,
    });
    host.edit(&close);
    let (catalog, closed) = updates();
    host.edit(&close);
    assert_eq!(
        fixture::observe(&host.socket)().0.version.revision,
        catalog.version.revision
    );
    assert!(catalog.terminals.iter().all(|entry| entry.name != moving));
    assert_eq!(closed[0].layout.blocks, split.layout.blocks);
    assert!(fixture::alive(&moving_pid));

    resize_tab(
        &host,
        &mut updates,
        SplitResize::Pane {
            pane: host.process(pane),
            amount: 5,
        },
        69,
    );

    let reopened = host.tab(&ApiRequest::Client(ClientRequest::UndoClose {
        client: None,
        target: CloseTarget::Blocks(CLOSED),
    }));
    assert_eq!(updates().1.as_slice(), slice::from_ref(&reopened));
    assert_eq!(reopened.layout.blocks, expected_panes);

    let geometry = |percent, top, bottom_right| {
        TiledLayout::join(
            SplitAxis::Vertical,
            SplitRatio::from_percent(percent).unwrap(),
            percent == 50,
            TiledLayout::Pane { pane: top },
            TiledLayout::join(
                SplitAxis::Horizontal,
                SplitRatio::from_percent(50).unwrap(),
                true,
                TiledLayout::Pane { pane: 1 },
                TiledLayout::Pane { pane: bottom_right },
            ),
        )
    };

    assert_eq!(reopened.layout.tree, geometry(69, 0, 2));
    assert_eq!(pid(&host.socket, &moving), moving_pid);

    host.edit(&ApiRequest::Window(WindowRequest::Arrange {
        id: DESTINATION,
        pane: host.process(pane),
        target: host.process(&moving),
        placement: PanePlacement::Swap,
    }));
    let (_, swapped) = updates();
    assert_eq!(swapped[0].layout.tree, geometry(69, 2, 0));
    assert_eq!(swapped[0].layout.blocks, expected_panes);
    assert_eq!(pid(&host.socket, &moving), moving_pid);

    let balanced = resize_tab(&host, &mut updates, SplitResize::Balance, 50);
    assert_eq!(balanced.layout.tree, geometry(50, 2, 0));
    assert_eq!(balanced.layout.blocks, expected_panes);
    assert_eq!(pid(&host.socket, &moving), moving_pid);
}

#[test]
fn separate_panes_can_be_adopted_once_as_a_tab_without_replacing_its_shells() {
    let host = Host::new();
    host.tab(&fixture::new_tab(DESTINATION));

    let second = fixture::detached_shell(&host.socket);

    let mut updates = fixture::observe(&host.socket);
    updates();
    let members = ["main", second.as_str()];
    let before = members.map(|member| pid(&host.socket, member));

    let layout = TiledLayout::join(
        SplitAxis::Vertical,
        SplitRatio::from_percent(63).unwrap(),
        false,
        TiledLayout::Pane { pane: 0 },
        TiledLayout::Pane { pane: 1 },
    );
    let tab = shared("Main", &members, layout);
    let adopt = |id: WindowId, tab: WindowLayout<String>| {
        ApiRequest::Window(WindowRequest::Create {
            id,
            layout: tab.map_blocks(|name| host.process(&name)),
            before: Some(DESTINATION),
        })
    };

    let adopted_id: WindowId = "abcdefabcdefabcdefabcdefabcdabcd".parse().unwrap();
    let alternate = "abcdefabcdefabcdefabcdefabcdabce".parse().unwrap();
    let adopted = host.tab(&adopt(adopted_id, tab.clone()));
    let (_, tabs) = updates();
    assert_eq!(tabs[1].id, DESTINATION);
    assert_eq!(tabs[0], adopted);
    assert_eq!(host.tab(&adopt(alternate, tab)), adopted);

    let partial = shared("Another", &["main"], TiledLayout::Pane { pane: 0 });
    host.reject(&adopt(alternate, partial));

    host.edit(&ApiRequest::Window(WindowRequest::CloseBlocks {
        at: host.version(),
        client: None,
        source: adopted_id,
        terminals: vec![host.process(&second)],
        close: CLOSED,
    }));
    let (catalog, closed) = updates();
    assert!(catalog.terminals.iter().all(|entry| entry.name != second));
    assert_eq!(closed[0].layout.blocks, host.blocks(["main"]));
    assert_eq!(pid(&host.socket, &second), before[1]);

    assert_eq!(
        host.tab(&ApiRequest::Client(ClientRequest::UndoClose {
            client: None,
            target: CloseTarget::Blocks(CLOSED)
        })),
        adopted
    );
    let (_, restored) = updates();
    assert_eq!(restored, tabs);
    assert_eq!(members.map(|member| pid(&host.socket, member)), before);
}

pub(super) fn adopt_main(process: kade_protocol::ProcessRef, id: WindowId) -> ApiRequest {
    ApiRequest::Window(WindowRequest::Create {
        id,
        layout: WindowLayout {
            name: "Adopted shell".into(),
            automatic_name: false,
            blocks: vec![process],
            tree: TiledLayout::Pane { pane: 0 },
            floating: Vec::new(),
        },
        before: None,
    })
}

#[test]
fn adopting_a_layout_with_a_minimized_first_pane_focuses_a_visible_one() {
    let host = Host::new();
    let second = fixture::detached_shell(&host.socket);
    let mut layout = shared(
        "Work",
        &["main", &second],
        TiledLayout::join(
            SplitAxis::Vertical,
            SplitRatio::from_percent(50).unwrap(),
            false,
            TiledLayout::Pane { pane: 0 },
            TiledLayout::Pane { pane: 1 },
        ),
    );
    layout.floating.push(
        serde_json::from_value(
            json!({"i": 0, "b": {"x": 0, "y": 0, "w": 256, "h": 222}, "m": true}),
        )
        .unwrap(),
    );
    let adopted = host.tab(&ApiRequest::Window(WindowRequest::Create {
        id: SOURCE,
        layout: layout.map_blocks(|name| host.process(&name)),
        before: None,
    }));
    assert_eq!(adopted.focus.focused_block_id, host.blocks([&second])[0]);
    assert_eq!(fixture::catalog_tab(&host.socket, SOURCE), Some(adopted));
}

#[test]
fn host_catalog_matches_lean_tab_traces() {
    let id: WindowId = "0123456789abcdef0123456789abcdef".parse().unwrap();

    for line in include_str!("../fixtures/tab-identity.tsv").lines() {
        let [actions, expected, undo_replies]: [&str; 3] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let host = Host::new();
        assert_eq!(actions.split(',').count(), expected.len());
        assert_eq!(expected.len(), undo_replies.len());

        let mut original = None;
        let mut undo = None;
        let initial = fixture::observe(&host.socket)().0;
        let mut revision = initial.version.revision;
        let main = initial.process("main").unwrap();
        let mut was_visible = false;

        for ((action, visibility), undo_reply) in actions
            .split(',')
            .zip(expected.bytes())
            .zip(undo_replies.bytes())
        {
            let run = |command: &ApiRequest| fixture::workspace_request(&host.socket, command);
            let result = match action {
                "create" => run(&fixture::new_tab(id)),
                "adopt" => run(&adopt_main(main, id)),
                "close" => run(&fixture::close_tab(&host.socket, id)),
                "undo" => fixture::resolve_undo(&host, None, UndoSelector::Window(id)).and_then(
                    |command| {
                        let result = run(&command);
                        if result.is_ok() {
                            undo = Some(command);
                        }
                        result
                    },
                ),
                "retry-undo" => run(undo.as_ref().expect("previous Undo")),
                _ => panic!("Unknown model action {action}"),
            };

            let undoing = matches!(action, "undo" | "retry-undo");
            if undoing {
                assert_eq!(result.is_ok(), undo_reply == b'1', "{actions} at {action}");
            }
            let (catalog, tabs) = fixture::observe(&host.socket)();
            let visible = visibility == b'1';
            revision += u64::from(visible != was_visible);
            let already_open = was_visible;
            was_visible = visible;

            let context = format!("{actions} at {action}: {result:?}");
            assert_eq!(catalog.version.revision, revision, "{context}");
            assert_eq!(tabs.len(), usize::from(visible), "{context}");

            if let Some(current) = tabs.first() {
                assert_eq!(current.id, id, "{context}");
                let first: &WindowView = original.get_or_insert_with(|| current.clone());
                assert_eq!(current, first, "{context}");
                if action == "adopt"
                    && first.layout.blocks != [catalog.process("main").unwrap().block]
                    || action == "create" && already_open
                    || undoing && undo_reply == b'0'
                {
                    assert!(result.is_err(), "{context}");
                } else {
                    assert_eq!(result.as_ref().unwrap().as_ref(), Some(first), "{context}");
                }
            } else if action == "close" && already_open {
                assert_eq!(result, Ok(None), "{context}");
            } else {
                assert!(result.is_err(), "{context}");
            }
        }
    }
}

#[test]
fn structural_selectors_share_one_order_and_reject_ambiguous_labels() {
    let host = Host::new();
    let session: SessionCreateReceipt = host.json(&["session", "new", "Project"]);
    let first: WindowView =
        host.json(&["window", "new", "--session", &session.id.to_string()[12..]]);
    let second: WindowView = host.json(&["window", "new", "--session", "project"]);
    let first_id = first.id.to_string();
    let second_id = second.id.to_string();
    host.run(&["window", "rename", "1", "Editor"]);
    host.run(&["window", "rename", "2", "editor"]);
    let bad = host
        .command()
        .args(["window", "close", "EDITOR"])
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&bad.stderr);
    assert!(!bad.status.success());
    assert!(
        error.contains(&first_id) && error.contains(&second_id),
        "{error}"
    );
    host.run(&["window", "rename", "2", "Tests"]);
    host.run(&["window", "move", "tests", "--before", "1"]);
    let script = format!(
        r#"
        assert(kade.window("EDITOR").id == "{first_id}")
        assert(kade.window("2").id == "{first_id}")
        assert(kade.window("1").id == "{second_id}")
    "#
    );
    host.run(&["lua", "-e", &script]);
    host.run(&[
        "block",
        "rename",
        &first.layout.blocks[0].to_string(),
        "Build logs",
    ]);
    host.run(&["block", "focus", "build logs"]);
    let (_, windows) = fixture::observe(&host.socket)();
    assert!(
        windows
            .iter()
            .any(|w| w.id == first.id && w.focus.is_active)
    );
    host.run(&["session", "rename", "project", "Work"]);
    assert_eq!(host.json::<SessionView>(&["session", "list"]).name, "Work");
}

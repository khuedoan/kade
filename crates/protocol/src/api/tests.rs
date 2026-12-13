use crate::api::catalog::{Catalog, CatalogDecoder, CatalogVersion, WorkspaceSnapshot};
use crate::api::discovery::WORKSPACE_PROTOCOL;
use crate::api::error::WorkspaceError;
use crate::api::framing::{CATALOG_SUBSCRIBE, WORKSPACE_CATALOG};
use crate::api::session::{MAX_HOSTED_SESSIONS, SessionView};
use crate::api::validation::{CatalogError, validate_windows};
use crate::api::window::{MAX_HOSTED_TERMINALS, MAX_HOSTED_WINDOWS, WindowLayout};
use crate::frame::{self, FRAME_LIMIT};
use crate::names::{next_host_name, next_tab_name};
use anyhow::Result;
use kade_session::BootId;
use serde_json::{Value, json};
use std::num::NonZeroU128;

const RUN: BootId = BootId(NonZeroU128::MIN);
const OTHER_RUN: BootId = BootId(NonZeroU128::new(2).unwrap());

fn catalog(epoch: BootId, revision: u64, panes: &[&str]) -> Value {
    let panes: Vec<_> = panes
        .iter()
        .enumerate()
        .map(|(n, id)| json!({"name": id, "block_id":format!("{:032x}",n+1), "process_id":format!("{:032x}",n+1)}))
        .collect();
    json!({
        "protocol": WORKSPACE_PROTOCOL, "epoch": epoch, "revision": revision, "terminals": panes, "sessions": [], "windows": [],
        "host_build": {"version": "test"}, "split_policy": "auto_balance", "undo_seconds": 60,
    })
}

fn header(epoch: BootId, revision: u64, panes: &[&str]) -> Vec<u8> {
    serde_json::to_vec(&catalog(epoch, revision, panes)).unwrap()
}

#[test]
fn a_user_title_can_match_a_generated_name() -> Result<()> {
    let tab: WindowLayout = serde_json::from_value(json!({
        "name": "Tab 2", "blocks": ["1".repeat(32)], "tree":{"k":"p","i":0}
    }))?;
    assert!(!tab.automatic_name);
    Ok(())
}

#[test]
fn lean_automatic_names() {
    let cases = include_str!("../../tests/fixtures/names.tsv");
    assert_eq!(cases.lines().count(), 32);
    for case in cases.lines() {
        let (numbers, expected) = case.split_once('\t').unwrap();
        let (host, tab) = expected.split_once('\t').unwrap();
        let names = |prefix: &str| {
            numbers
                .split_whitespace()
                .map(|n| format!("{prefix} {n}"))
                .collect::<Vec<_>>()
        };
        let hosts = names("host");
        let tabs = names("TAB");

        assert_eq!(
            next_host_name(hosts.iter().map(String::as_str)),
            format!("Host {host}"),
            "{case}"
        );
        assert_eq!(
            next_tab_name(tabs.iter().map(String::as_str)),
            format!("Tab {tab}"),
            "{case}"
        );
    }

    let names = ["Main", "TAB 2", "tab 2", "Tab 03"];
    assert_eq!(next_tab_name(names.into_iter()), "Tab 3");
}

#[test]
fn subscription_returns_a_complete_workspace() -> Result<()> {
    let mut wire = Vec::new();
    let mut decoder = CatalogDecoder::subscribe(&mut wire)?;
    assert_eq!(
        frame::read_frame(&mut wire.as_slice())?,
        (CATALOG_SUBSCRIBE, WORKSPACE_CATALOG.to_vec())
    );
    let initial = header(RUN, 0, &[]);
    let snapshot = decoder.receive(b'm', &initial)?.unwrap();
    assert_eq!(snapshot.windows, Vec::new());
    decoder.receive(b'm', &initial).unwrap_err();
    Ok(())
}

#[test]
fn a_receipt_is_visible_at_its_own_revision_in_the_same_epoch() {
    let version = |epoch: BootId, revision| CatalogVersion { epoch, revision };
    let receipt = version(RUN, 3);
    assert!(!version(RUN, 2).observes(&receipt));
    assert!(version(RUN, 3).observes(&receipt));
    assert!(version(RUN, 4).observes(&receipt));
    assert!(!version(OTHER_RUN, 4).observes(&receipt));
}

#[test]
fn catalog_version_keeps_the_flat_wire_format() -> Result<()> {
    let json = catalog(RUN, 42, &[]);
    let encoded = serde_json::to_value(serde_json::from_value::<Catalog>(json.clone())?)?;
    assert_eq!(encoded["epoch"], RUN.to_string());
    assert_eq!(encoded["revision"], 42);
    assert!(encoded.get("version").is_none());
    for invalid in [
        "",
        "host",
        "00000000000000000000000000000000",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        let mut malformed = json.clone();
        malformed["epoch"] = json!(invalid);
        serde_json::from_value::<Catalog>(malformed).unwrap_err();
    }

    for field in [
        "protocol",
        "epoch",
        "revision",
        "host_build",
        "split_policy",
        "undo_seconds",
    ] {
        let mut invalid = json.clone();
        invalid.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<Catalog>(invalid).is_err(),
            "{field}"
        );
    }
    Ok(())
}

#[test]
fn a_tab_rename_sends_one_row_and_reuses_the_prior_inventory() -> Result<()> {
    let names: Vec<String> = (1..=24).map(|n| format!("terminal-{n}")).collect();
    let mut initial = catalog(
        RUN,
        1,
        &names.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    initial["windows"] = names
        .iter()
        .enumerate()
        .map(|(n, name)| {
            json!({
                "id": format!("{:032x}", n + 1),
                "is_active":n==0,"focused_block_id":format!("{:032x}", n + 1),
                "layout": { "name": name, "blocks": [format!("{:032x}",n+1)], "tree": {"k": "p", "i": 0} }
            })
        })
        .collect();
    let mut decoder = CatalogDecoder::default();
    let before = decoder
        .receive(b'm', &serde_json::to_vec(&initial)?)?
        .unwrap();
    let mut after = before.clone();
    after.catalog.version.revision += 1;
    after.windows[7].layout.name = "deploy".into();
    let mut bytes = Vec::new();
    after.write_after(&mut bytes, Some(&before))?;
    let (tag, bytes) = frame::read_frame(&mut bytes.as_slice())?;
    assert_eq!(tag, b'd');
    let update: Value = serde_json::from_slice(&bytes)?;
    assert!(update.get("terminals").is_none());
    assert!(update.get("sessions").is_none());
    let tabs = update["windows"].as_array().unwrap();
    assert_eq!(tabs.iter().filter(|row| row.is_object()).count(), 1);
    assert_eq!(tabs[7]["layout"]["name"], "deploy");
    let next = decoder.receive(tag, &bytes)?.unwrap();
    assert_eq!(serde_json::to_value(next)?, serde_json::to_value(after)?);
    Ok(())
}

#[test]
fn catalog_order_is_scoped_to_the_stream() -> Result<()> {
    let snapshot = |epoch, revision| header(epoch, revision, &["main"]);

    let mut decoder = CatalogDecoder::default();
    assert_eq!(
        decoder
            .receive(b'm', &snapshot(RUN, 4))?
            .unwrap()
            .catalog
            .terminals[0]
            .name,
        "main"
    );

    assert!(decoder.receive(b'h', &[])?.is_none());
    for (host, base, next) in [(RUN, 4, 3), (RUN, 4, 4), (RUN, 3, 6), (OTHER_RUN, 4, 6)] {
        let invalid = json!({"base":{"epoch":host, "revision":base}, "revision":next,"focus":null});
        decoder
            .receive(b'd', &serde_json::to_vec(&invalid)?)
            .unwrap_err();
    }
    let mut delta = json!({"base":{"epoch":"00000000000000000000000000000001","revision":4},"revision":6,"focus":null,"terminals":[4]});
    decoder
        .receive(b'd', &serde_json::to_vec(&delta)?)
        .unwrap_err();
    delta["terminals"] = json!([0, 0]);
    decoder
        .receive(b'd', &serde_json::to_vec(&delta)?)
        .unwrap_err();
    delta["terminals"] = json!([0]);
    let updated = decoder
        .receive(b'd', &serde_json::to_vec(&delta)?)?
        .unwrap();
    assert_eq!(updated.catalog.terminals[0].name, "main");
    assert_eq!(updated.catalog.version.revision, 6);

    let mut reconnected = CatalogDecoder::default();
    assert!(
        reconnected
            .receive(b'm', &snapshot(OTHER_RUN, 1))?
            .is_some()
    );
    Ok(())
}

#[test]
fn catalog_rejects_invalid_pane_lists_before_advancing_stream_order() -> Result<()> {
    let mut decoder = CatalogDecoder::default();
    let mut unknown = catalog(RUN, 9, &["main"]);
    unknown["terminals"][0]["kind"] = json!("unknown");
    decoder
        .receive(b'm', &serde_json::to_vec(&unknown)?)
        .unwrap_err();
    unknown["terminals"][0] = json!({"name":"main","block_id":"a".repeat(32)});
    decoder
        .receive(b'm', &serde_json::to_vec(&unknown)?)
        .unwrap_err();
    decoder
        .receive(b'm', &header(RUN, 9, &["main", "main"]))
        .unwrap_err();
    decoder
        .receive(b'm', &header(RUN, 9, &["main other"]))
        .unwrap_err();
    let snapshot = decoder
        .receive(b'm', &header(RUN, 1, &["main", "two"]))?
        .unwrap();
    assert_eq!(snapshot.catalog.version.revision, 1);
    let names: Vec<_> = snapshot
        .catalog
        .terminals
        .iter()
        .map(|pane| pane.name.as_str())
        .collect();
    assert_eq!(names, ["main", "two"]);
    Ok(())
}

#[test]
fn services_cannot_alias_terminals_or_occupy_a_window() -> Result<()> {
    let mut view = catalog(RUN, 0, &["main"]);
    let id = "a".repeat(32);
    view["services"] =
        json!([{"block_id":id,"session":null,"provider":{"kind":"dial_tunnel","port":8010}}]);
    let mut decoder = CatalogDecoder::default();
    let initial = decoder.receive(b'm', &serde_json::to_vec(&view)?)?.unwrap();
    assert_eq!(initial.catalog.services.len(), 1);

    let change =
        |services: Value| json!({"base":initial.catalog.version,"revision":1,"services":services});
    for invalid in [
        change(json!([0, 0])),
        change(
            json!([{"block_id":view["terminals"][0]["block_id"],"session":null,"provider":{"kind":"listen_tunnel","port":8010}}]),
        ),
        change(
            json!([{"block_id":id,"session":"b".repeat(32),"provider":{"kind":"filesystem","root":"/tmp"}}]),
        ),
    ] {
        decoder
            .receive(b'd', &serde_json::to_vec(&invalid)?)
            .unwrap_err();
    }
    let mut window = change(json!([0]));
    window["windows"] = json!([{"id":"c".repeat(32),"focused_block_id":id,"is_active":true,
        "layout":{"name":"Service","blocks":[id],"tree":{"k":"p","i":0}}}]);
    decoder
        .receive(b'd', &serde_json::to_vec(&window)?)
        .unwrap_err();
    let closed = decoder
        .receive(b'd', &serde_json::to_vec(&change(json!([])))?)?
        .unwrap();
    assert_eq!(closed.catalog.services, []);
    Ok(())
}

#[test]
fn workspace_catalog_publishes_only_complete_snapshots() -> Result<()> {
    let mut decoder = CatalogDecoder::default();
    decoder.receive(b'd', b"{}").unwrap_err();
    assert!(decoder.receive(b'm', &[])?.is_none());
    decoder.receive(b'h', &[]).unwrap_err();
    assert!(decoder.receive(b'm', &[])?.is_none());
    assert!(decoder.receive(b'i', b"{")?.is_none());
    decoder.receive(b'x', &[]).unwrap_err();
    let first = header(RUN, 1, &["p"]);
    decoder.receive(b'm', &first)?.unwrap();
    assert!(decoder.receive(b'd', &[])?.is_none());
    decoder.receive(b'm', &first).unwrap_err();
    let valid = br#"{"base":{"epoch":"00000000000000000000000000000001","revision":1},"revision":2,"focus":null}"#;
    assert_eq!(
        decoder
            .receive(b'd', valid)?
            .unwrap()
            .catalog
            .version
            .revision,
        2
    );
    Ok(())
}

#[test]
fn duplicate_blocks_and_processes_cannot_appear_under_two_names() -> Result<()> {
    for key in ["block_id", "process_id"] {
        let mut value = catalog(RUN, 1, &["main", "other"]);
        value["terminals"][1][key] = value["terminals"][0][key].clone();
        let mut decoder = CatalogDecoder::default();
        assert!(
            decoder
                .receive(b'm', &serde_json::to_vec(&value)?)
                .is_err_and(|e| matches!(e, WorkspaceError::Catalog(CatalogError::Duplicate(_)))),
            "{key}"
        );
    }
    Ok(())
}

#[test]
fn a_full_workspace_can_stream_snapshots_and_deltas() -> Result<()> {
    let mut catalog = catalog(RUN, 2, &[]);
    let session_id = |i: usize| format!("{:032x}", i % MAX_HOSTED_SESSIONS + 1);
    let label = "\\".repeat(64);
    catalog["sessions"] = (0..MAX_HOSTED_SESSIONS)
        .map(|i| json!({"id": session_id(i), "name": label}))
        .collect();
    catalog["terminals"] = (0..MAX_HOSTED_TERMINALS)
        .map(|i| {
            let id = format!("{:032x}", i + 1);
            json!({"name": format!("{i:064}"), "block_id": id, "process_id": id,
                "session": session_id(i), "label": label})
        })
        .collect();
    catalog["windows"] = (0..MAX_HOSTED_WINDOWS)
        .map(|i| {
            let id = format!("{:032x}", i + 1);
            json!({"id": id, "session": session_id(i), "focused_block_id": id,
                "is_active": i < MAX_HOSTED_SESSIONS,
                "layout":{"name": label, "blocks":[id], "tree":{"k":"p","i":0}}})
        })
        .collect();
    let workspace: WorkspaceSnapshot = serde_json::from_value(catalog)?;
    let mut delta = workspace.clone();
    delta.catalog.version.revision += 1;
    delta.windows.reverse();
    for terminal in &mut delta.catalog.terminals {
        terminal.label = Some("\"".repeat(64));
    }

    let mut decoder = CatalogDecoder::default();
    for (snapshot, before) in [(&workspace, None), (&delta, Some(&workspace))] {
        let mut wire = Vec::new();
        snapshot.write_after(&mut wire, before)?;
        assert!(wire.len() > FRAME_LIMIT);
        let mut input = wire.as_slice();
        loop {
            let (kind, bytes) = frame::read_frame(&mut input)?;
            if let Some(decoded) = decoder.receive(kind, &bytes)? {
                assert_eq!(input, [] as [u8; 0]);
                assert_eq!(decoded.catalog.sessions, snapshot.catalog.sessions);
                assert_eq!(decoded.catalog.terminals, snapshot.catalog.terminals);
                assert_eq!(decoded.windows, snapshot.windows);
                break;
            }
        }
    }

    let mut too_many = delta.clone();
    too_many.catalog.version.revision += 1;
    too_many.windows.push(workspace.windows[0].clone());
    let mut wire = Vec::new();
    too_many.write_after(&mut wire, Some(&delta))?;
    let mut input = wire.as_slice();
    loop {
        let (kind, bytes) = frame::read_frame(&mut input)?;
        match decoder.receive(kind, &bytes) {
            Ok(None) => (),
            Err(WorkspaceError::Catalog(CatalogError::Limit)) => break,
            other => panic!("unexpected result for oversized delta: {other:?}"),
        }
    }
    Ok(())
}

#[test]
fn a_missing_session_id_cannot_resolve_to_a_display_name() {
    let original = "a".repeat(32);
    let replacement = SessionView {
        id: "b".repeat(32).parse().unwrap(),
        name: original.clone(),
    };
    assert_eq!(SessionView::resolve([&replacement], &original).ok(), None);
    assert!(validate_windows([&replacement], [], |_| false).is_err());
    assert!(SessionView::valid_name(&"a".repeat(31)));
    assert!(SessionView::valid_name(&"z".repeat(32)));
}

#[test]
fn malformed_layout_is_excluded_from_the_catalog() -> Result<()> {
    let mut decoder = CatalogDecoder::default();
    let mut snapshot = catalog(RUN, 1, &["p"]);
    let block = "01".repeat(16);
    snapshot["terminals"][0]["block_id"] = json!(block);
    for (panes, index, focused) in [
        (vec![block.clone(), block.clone()], 0, block.clone()),
        (vec![block.clone()], 2, block.clone()),
        (vec!["2".repeat(32)], 0, "2".repeat(32)),
        (vec![block], 0, "2".repeat(32)),
    ] {
        snapshot["windows"] = json!([{
            "id":"0123456789abcdef0123456789abcdef","focused_block_id":focused,"is_active":true,
            "layout":{"name":"Tab", "blocks":panes,"tree":{"k":"p","i":index}}
        }]);
        decoder
            .receive(b'm', &serde_json::to_vec(&snapshot)?)
            .unwrap_err();
    }
    Ok(())
}

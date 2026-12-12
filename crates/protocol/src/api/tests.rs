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

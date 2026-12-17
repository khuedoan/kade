use super::{Checkpoint, CheckpointWriter, MAX_SNAPSHOT_BYTES, Store, TabState};
use crate::workspace::Workspace;
use anyhow::Result;
use kade_protocol::WindowId;
use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;
use serde_json::{Value, json};
use std::fs;
use std::num::NonZeroU128;
use std::sync::Arc;
use tempfile::TempDir;

fn store(dir: &TempDir) -> Store {
    let desktop = dir.path().join("desktop");
    kade_paths::private_directory(&desktop).unwrap();
    Store {
        path: desktop.join("view.json"),
        target: "local".into(),
    }
}

const EDITOR: WindowId = WindowId(NonZeroU128::MIN);

fn state(revision: u64) -> Checkpoint<bool> {
    let first = "1".repeat(32);
    let second = "2".repeat(32);
    let id = EDITOR;
    let mut structure = json!({
        "protocol": WORKSPACE_PROTOCOL,
        "epoch": "1".repeat(32), "revision": revision, "sessions": [],
        "host_build": {"version": "test"}, "split_policy": "auto_balance", "undo_seconds": 60,
        "terminals": [
            {"name":"first","label":"nvim","block_id":first,"process_id":first},
            {"name":"second","label":"nvim","block_id":second,"process_id":second},
            {"name":"detached","block_id":"3".repeat(32),"process_id":"3".repeat(32)}
        ]
    });
    structure["windows"] = json!([{
        "id":id, "is_active":true, "focused_block_id":second, "zoomed_block_id":second,
        "layout":{"name":"Editor","blocks":[first,second],
            "tree":{"k":"s","d":"x","r":0.65,"a":{"k":"p","i":0},"b":{"k":"p","i":1}},
            "floating":[{"i":1,"b":{"x":0,"y":0,"w":256,"h":222}}]}
    }]);
    Checkpoint {
        structure: Arc::new(serde_json::from_value(structure).unwrap()),
        tabs: vec![TabState {
            id,
            muted: true,
            unread: false,
        }],
        active: Some(id),
        preferences: false,
    }
}

#[test]
fn offline_reopen_uses_the_host_structure_and_local_view_preferences() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let store = store(&temp);
    let expected = state(42);
    store.save(state(42))?;
    let restored = store.load::<bool>()?.unwrap();
    assert_eq!(
        serde_json::to_value(&expected.structure)?,
        serde_json::to_value(&restored.structure)?
    );
    assert!(restored.tabs[0].muted && !restored.preferences);
    let tracker = Workspace::from_cache(restored.structure);
    assert!(!tracker.connected());
    assert!(!tracker.accepts_split(restored.active.unwrap()));
    assert_eq!(
        tracker.tab(restored.active.unwrap()).unwrap().layout.blocks,
        expected.structure.windows[0].layout.blocks
    );
    Ok(())
}

#[test]
fn invalid_and_oversized_checkpoints_preserve_the_last_good_file() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let store = store(&temp);
    store.save(state(1))?;
    let original = fs::read(&store.path)?;
    let mut repeated = state(2);
    repeated.tabs.push(TabState {
        id: EDITOR,
        muted: false,
        unread: false,
    });
    let mut oversized = state(3);
    Arc::make_mut(&mut oversized.structure).catalog.terminals[0].label =
        Some("x".repeat(usize::try_from(MAX_SNAPSHOT_BYTES)?));
    for invalid in [repeated, oversized] {
        assert!(store.save(invalid).is_err());
        assert_eq!(fs::read(&store.path)?, original);
    }
    Ok(())
}

fn prepare(store: &Store, case: &str) -> Result<Option<Vec<u8>>> {
    if case == "first" {
        return Ok(None);
    }
    store.save(state(0))?;
    let mut saved: Value = serde_json::from_slice(&fs::read(&store.path)?)?;
    let structure = &mut saved["state"]["structure"];
    let tab = &mut structure["windows"][0]["layout"];
    match case {
        "valid" | "truncated" => (),
        "future" => saved["version"] = json!(super::SNAPSHOT_VERSION + 1),
        "wrong-target" => saved["target"] = json!("other"),
        "wrong-protocol" => structure["protocol"] = json!(0),
        "duplicate" => structure["terminals"][1]["name"] = json!("first"),
        "missing-pane" => {
            structure["terminals"].as_array_mut().unwrap().remove(1);
        }
        "invalid-float" => tab["floating"][0]["b"]["w"] = json!(0),
        "minimized-focus" => tab["floating"][0]["m"] = json!(true),
        "all-floating" => tab["floating"][0]["s"] = json!([0]),
        "missing-window" => saved["state"]["active"] = json!(WindowId(NonZeroU128::MAX)),
        _ => panic!("unknown case {case}"),
    }

    let mut bytes = serde_json::to_vec(&saved)?;
    if case == "truncated" {
        bytes.truncate(bytes.len() / 2);
    }

    fs::write(&store.path, &bytes)?;
    Ok(Some(bytes))
}

#[test]
fn lean_checkpoint_selection() -> Result<()> {
    fn window(id: u128) -> WindowId {
        WindowId(NonZeroU128::new(id).unwrap())
    }

    let mut snapshot = state(42).structure;
    let detached = snapshot.catalog.terminals[2].block_id;
    Arc::make_mut(&mut snapshot)
        .windows
        .push(serde_json::from_value(json!({
            "id":window(2), "is_active":false, "focused_block_id":detached,
            "layout":{"name":"Build","blocks":[detached],"tree":{"k":"p","i":0}}
        }))?);
    snapshot.validate()?;
    let workspace = Workspace::from_cache(snapshot);
    let (pending, latest) = async_channel::bounded(1);
    let writer = CheckpointWriter {
        pending,
        worker: None,
    };

    for trace in include_str!("../../../tests/fixtures/checkpoint-selection.tsv").lines() {
        let [visible, active, expected, selected] =
            trace.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let tabs = |ids: &str| {
            ids.chars()
                .filter_map(|c| c.to_digit(10))
                .map(|id| window(u128::from(id)))
                .collect::<Vec<_>>()
        };
        let open = tabs(visible);
        let views = || {
            open.iter().map(|&id| TabState {
                id,
                muted: false,
                unread: true,
            })
        };
        writer.save(&workspace, views(), EDITOR, false);
        writer.save(&workspace, views(), window(active.parse()?), true);

        let saved = latest.try_recv()?;
        saved.validate()?;
        assert!(saved.preferences);
        assert_eq!(
            saved.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(),
            tabs(expected),
            "{trace}"
        );
        assert_eq!(
            saved.active,
            NonZeroU128::new(selected.parse()?).map(WindowId),
            "{trace}"
        );
        assert!(latest.is_empty());
    }
    Ok(())
}

#[test]
fn lean_desktop_recovery() -> Result<()> {
    for line in include_str!("../../../tests/fixtures/desktop-recovery.tsv").lines() {
        let [case, owns, restored, revision, aside] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let [owns, restored, aside] = [owns, restored, aside].map(|flag| flag == "true");
        let temp = tempfile::tempdir()?;
        let store = store(&temp);
        let before = prepare(&store, case)?;
        let other = (!owns).then(|| store.lock()).transpose()?;

        let opened = store.clone().restore::<bool>();
        assert_eq!(
            opened.is_ok(),
            owns || case == "first" || restored,
            "{line}"
        );

        let (snapshot, writer) = opened.unwrap_or_default();
        assert_eq!(snapshot.is_some(), restored, "{line}");
        assert_eq!(writer.is_some(), owns, "{line}");

        if let Some(writer) = writer {
            store.lock().unwrap_err();

            for n in 1..=32 {
                let state = state(n);
                let tracker = Workspace::from_cache(state.structure);
                writer.save(&tracker, state.tabs.into_iter(), EDITOR, state.preferences);
            }
            drop(writer);
            let saved = store.load::<bool>()?.unwrap();
            assert_eq!(
                saved.structure.catalog.version.revision,
                revision.parse::<u64>()?,
                "{line}"
            );
            assert_eq!(saved.structure.windows, state(0).structure.windows);
            let kept = fs::read(store.path.with_extension("unreadable")).ok();
            assert_eq!(kept, before.filter(|_| aside), "{line}");
        } else {
            assert_eq!(fs::read(&store.path).ok(), before, "{line}");
        }

        drop(other);
        drop(store.lock()?);
    }

    Ok(())
}

#[test]
fn symlinks_cannot_redirect_a_layout_or_its_lock() -> Result<()> {
    use std::os::unix::fs as unix;

    let temp = tempfile::tempdir()?;
    let store = store(&temp);
    let target = temp.path().join("elsewhere");
    fs::write(&target, b"keep")?;

    unix::symlink(&target, store.path.with_extension("lock"))?;
    let (snapshot, writer) = store.clone().restore::<bool>()?;
    assert!(snapshot.is_none() && writer.is_none());

    unix::symlink(&target, &store.path)?;
    assert!(store.restore::<bool>().is_err());
    assert_eq!(fs::read(target)?, b"keep");

    Ok(())
}

#[test]
fn a_link_to_another_snapshot_directory_cannot_redirect_the_writer() -> Result<()> {
    use std::os::unix::fs as unix;
    let temp = tempfile::tempdir()?;
    let store = store(&temp);
    let alias = temp.path().join("alias");
    unix::symlink(store.path.parent().unwrap(), &alias)?;
    let redirected = Store {
        path: alias.join("view.json"),
        ..store
    };
    assert!(redirected.restore::<bool>().is_err());
    assert!(!alias.join("view.lock").exists());
    Ok(())
}

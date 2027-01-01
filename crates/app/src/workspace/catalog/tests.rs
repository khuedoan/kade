use crate::session::{TEST_BOOT, catalog, scene_process};
use anyhow::Result;
use kade_client::session::structure::{
    LaunchDirectory, LaunchTarget, Rejection, Reply, Submission,
};
use kade_client::workspace::{AdmittedEdit, Workspace};
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::validation::validate_windows;
use kade_protocol::api::window::{LayoutEdit, SplitResize};
use kade_protocol::{BootId, WindowId};
use serde_json::json;
use std::num::NonZeroU128;
use std::sync::Arc;

const HOSTED: WindowId = WindowId(NonZeroU128::new(2).unwrap());
const OTHER: WindowId = WindowId(NonZeroU128::new(3).unwrap());

fn host(epoch: char) -> Result<Workspace> {
    Ok(engine_for(snapshot(epoch)?))
}

fn engine_for(snapshot: WorkspaceSnapshot) -> Workspace {
    let mut engine = Workspace::default();
    engine.update(&Arc::new(snapshot.into())).unwrap();
    engine
}

fn run(epoch: char) -> BootId {
    BootId(NonZeroU128::new(u128::from(epoch)).unwrap())
}

fn snapshot(epoch: char) -> Result<WorkspaceSnapshot> {
    let mut catalog = catalog(run(epoch), 1, &json!([{"name":"main"}]));
    catalog["sessions"] = json!([{"id":"00000000000000000000000000000001","name":"Work"}]);
    let catalog = serde_json::from_value(catalog)?;

    Ok(WorkspaceSnapshot {
        catalog,
        windows: vec![serde_json::from_value(json!({
            "id": HOSTED,"is_active":true,"focused_block_id":scene_process("main").block,
            "layout": {"name":"Shell","blocks":[scene_process("main").block],"tree":{"k":"p","i":0}}
        }))?],
    })
}

#[test]
fn a_late_exit_cannot_hide_a_reused_name_or_change_another_window() -> Result<()> {
    let shared = Arc::new(snapshot('A')?.into());
    let mut first = Workspace::default();
    let mut second = Workspace::default();
    first.update(&shared).unwrap();
    second.update(&shared).unwrap();
    let old = first.process("main").unwrap();
    first.exited(old);
    assert!(first.pane("main").is_none());
    assert!(first.process("main").is_none());
    assert_eq!(second.process("main"), Some(old));

    first.update(&Arc::new(snapshot('B')?.into())).unwrap();
    first.exited(old);
    let replacement = first.process("main").unwrap();
    assert_ne!(old, replacement);
    assert_eq!(first.process_name(replacement), Some("main"));
    assert_eq!(first.process_name(old), None);
    Ok(())
}

#[test]
fn a_session_with_an_unplaced_block_is_not_empty() -> Result<()> {
    let mut snapshot = snapshot('A')?;
    let id = snapshot.catalog.sessions[0].id;
    snapshot.windows.clear();
    assert!(engine_for(snapshot.clone()).empty_session(id));
    snapshot.catalog.terminals[0].session = Some(id);
    assert!(!engine_for(snapshot).empty_session(id));
    Ok(())
}

#[test]
fn shell_reports_use_only_the_current_catalog_name() -> Result<()> {
    for (name, expected) in [
        (Some("builder"), Some("builder")),
        (Some("ignored\nname"), None),
        (Some("  "), None),
        (None, None),
    ] {
        let mut metadata = catalog(TEST_BOOT, 1, &json!([]));
        metadata["host_name"] = json!(name);
        let mut catalog = engine_for(WorkspaceSnapshot {
            catalog: serde_json::from_value(metadata)?,
            windows: Vec::new(),
        });
        assert_eq!(catalog.reported_host(), expected);
        catalog.disconnect();
        assert_eq!(catalog.reported_host(), None);
    }

    Ok(())
}

#[test]
fn lean_pane_owners() -> Result<()> {
    let key = |n: &str| format!("{n:0>32}");
    let shell = |n: &str| format!("shell-{}", key(n));

    for line in include_str!("../../../tests/fixtures/pane-owners.tsv").lines() {
        let [layout, pane, owner, number]: [&str; 4] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let mut tabs = Vec::new();
        for record in layout.split(',').filter(|row| *row != "-") {
            let (id, members) = record.split_once(':').unwrap();
            let panes: Vec<_> = members.chars().map(|m| shell(&m.to_string())).collect();
            let layout = match panes.len() {
                1 => json!({"k":"p","i":0}),
                2 => json!({"k":"s","d":"x","r":0.5,"a":{"k":"p","i":0},"b":{"k":"p","i":1}}),
                _ => panic!("invalid pane count in {line}"),
            };
            tabs.push(serde_json::from_value(json!({
                "id": key(id), "is_active":tabs.is_empty(),"focused_block_id":scene_process(&panes[0]).block,
                "layout": {"name":format!("Tab {id}"), "blocks":panes.iter().map(|name|scene_process(name).block).collect::<Vec<_>>(), "tree":layout}
            }))?);
        }
        let ids = ["1", "3", "2"].map(shell);
        validate_windows([], &tabs, |block| {
            ids.iter().any(|id| &scene_process(id).block == block)
        })?;

        let catalog = engine_for(WorkspaceSnapshot {
            catalog: serde_json::from_value(catalog(
                TEST_BOOT,
                1,
                &json!(ids.each_ref().map(|id| json!({"name":id}))),
            ))?,
            windows: tabs,
        });

        assert!(
            catalog.terminals().map(|entry| entry.name).eq(&ids),
            "{line}"
        );

        let name = shell(pane);
        assert_eq!(
            catalog.containing(&name).map(|t| &t.id),
            (owner != "0").then(|| key(owner).parse().unwrap()).as_ref(),
            "{line}"
        );
        assert_eq!(
            catalog.pane(&name).unwrap().title,
            format!("Shell {number}"),
            "{line}"
        );
    }

    Ok(())
}

#[test]
fn lean_opening_sessions() -> Result<()> {
    let session =
        |s: &str| (s != "-").then(|| format!("{s:0>32}").parse().expect("valid session ID"));

    for line in include_str!("../../../tests/fixtures/opening-sessions.tsv").lines() {
        let [event, requested, listed, expected, editable] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let mut old = host('A')?;
        assert!(!old.accepts_split(OTHER));

        let target = LaunchTarget::Window {
            session: session(requested).into(),
            directory: LaunchDirectory::Default,
        };
        let opened = old
            .launch_pane(OTHER, crate::test_pane(1), target)
            .map(|launch| launch.submission);
        assert!(matches!(opened, Ok(Submission::Send(_))), "{line}");
        if event == "disconnect" {
            old.disconnect();
        }

        let mut next = snapshot(if event == "restart" { 'B' } else { 'A' })?;
        if listed != "?" {
            let tab = &mut next.windows[0];
            tab.id = OTHER;
            tab.session = session(listed);
        }

        next.catalog.version.revision += 1;
        old.update(&Arc::new(next.into())).unwrap();
        let mut next = old;
        assert_eq!(
            next.window_session(OTHER, session(requested)),
            session(expected),
            "{line}"
        );
        assert_eq!(
            next.accepts_split(OTHER),
            editable.parse::<bool>()?,
            "{line}"
        );
        if listed != "?" {
            assert!(!next.opening(OTHER), "{line}");
        }

        next.disconnect();
        assert!(!next.accepts_split(OTHER), "{line}");
    }

    Ok(())
}

#[test]
fn lean_catalog_disconnects() -> Result<()> {
    for line in include_str!("../../../tests/fixtures/catalog-edits.tsv").lines() {
        let [events, last, live, editors] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let mut catalog = Workspace::default();
        for event in events.chars() {
            if event == '-' {
                catalog.disconnect();
            } else {
                catalog.update(&Arc::new(snapshot(event)?.into()));
            }
        }

        let cached = catalog.version().map(|v| v.epoch);
        let expected = (last != "-").then(|| run(last.parse().unwrap()));
        let online = live.parse::<bool>()?;
        assert_eq!(cached, expected, "{line}");
        assert_eq!(catalog.connected(), online, "{line}");
        assert_eq!(catalog.live_epoch().is_some(), online, "{line}");
        assert_eq!(catalog.live_version().is_some(), online, "{line}");
        assert_eq!(catalog.live_sessions().is_some(), online, "{line}");

        assert_eq!(catalog.can_group_sessions(), online, "{line}");

        let mut actual = String::new();

        for id in [OTHER, HOSTED] {
            actual.push(catalog.live_window(id).map_or('-', |entry| {
                assert_eq!(entry.id, id, "{line}");
                'H'
            }));
        }

        assert_eq!(actual, editors, "{line}");
    }

    Ok(())
}

#[test]
fn only_a_live_host_can_admit_layout_writes() -> Result<()> {
    let mut catalog = host('A')?;
    let submit = |catalog: &mut Workspace| {
        catalog.edit_layout(HOSTED, LayoutEdit::Split(SplitResize::Balance))
    };

    let Ok(AdmittedEdit {
        submission: Submission::Send(first),
        projected: Some(_),
    }) = submit(&mut catalog)
    else {
        panic!("live host did not admit a layout write");
    };
    assert_eq!(first.request().epoch(), run('A'));

    catalog.disconnect();
    assert!(matches!(submit(&mut catalog), Err(Rejection::Disconnected)));
    assert!(!catalog.pending_write(HOSTED));

    catalog.update(&Arc::new(snapshot('A')?.into())).unwrap();
    let Ok(AdmittedEdit {
        submission: Submission::Send(next),
        projected: Some(_),
    }) = submit(&mut catalog)
    else {
        panic!("the old queue survived a reconnect");
    };
    assert_eq!(next.request().epoch(), run('A'));
    let saved = snapshot('A')?.catalog.version;
    assert!(
        catalog
            .complete(Reply::Edited(first.request().clone(), Ok(saved)))
            .is_none()
    );
    assert!(
        catalog
            .complete(Reply::Edited(next.request().clone(), Ok(saved)))
            .is_some()
    );

    Ok(())
}

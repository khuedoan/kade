use super::{Link, SessionLink};
use crate::session;
use anyhow::Result;
use kade_client::connection::Access;
use kade_client::connection::hosts::SavedHost;
use kade_client::host::Host;
use kade_client::workspace::Workspace;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::{BootId, SessionId};
use serde_json::json;
use std::sync::Arc;

const BOOT: &str = "00000000000000000000000000000001";
const WORK: &str = "00000000000000000000000000000002";
const OTHER: &str = "00000000000000000000000000000003";
const PEER: &str = "5866666666666666666666666666666666666666666666666666666666666666";
const OTHER_PEER: &str = "14361b133182ce7aa97ddf22370a7fe436446e30323f3ec0c7a2ea4cd95c58da";

#[test]
fn settings_and_diagnostics_keep_their_exact_addresses() {
    for (url, link) in [
        ("kade:settings", Link::Settings),
        ("kade://settings", Link::Settings),
        ("kade:diagnostics", Link::Diagnostics),
        ("kade://diagnostics", Link::Diagnostics),
    ] {
        assert_eq!(Link::parse(url), Some(link));
    }

    for url in [
        "kade://settings/server",
        "kade://settings?approve=true",
        "kade://settings#diagnostics",
        "kade://user:secret@settings",
        "kade://settings:80",
        "kade://%73ettings",
        "kade:///settings",
        "kade://connect",
        "kade://run?command=touch%20test",
        "file:///settings",
        "https://settings",
    ] {
        assert!(Link::parse(url).is_none(), "{url}");
    }
}

#[test]
fn session_addresses_require_the_canonical_machine_run_and_session() {
    for machine in ["local", PEER] {
        let url = format!("kade://session/{machine}/{BOOT}/{WORK}");
        let Some(Link::Session(link)) = Link::parse(&url) else {
            panic!("Expected session link for {url}");
        };
        assert_eq!(link.to_string(), url);
        for suffix in ["/", "?command=echo", "#fragment", "\n", "%20"] {
            assert!(Link::parse(&format!("{url}{suffix}")).is_none());
        }
    }

    for machine in [
        "",
        "office",
        "%6cocal",
        "localhost:123",
        "kadepair1.invalid",
        "file:///tmp/tty.sock",
        &OTHER_PEER.to_uppercase(),
    ] {
        let url = format!("kade://session/{machine}/{BOOT}/{WORK}");
        assert!(Link::parse(&url).is_none(), "{url}");
    }

    for path in [
        format!("local/{BOOT}"),
        format!("local/{BOOT}/Work"),
        format!("local/{BOOT}/{}", "0".repeat(32)),
        format!("local/1/{WORK}"),
    ] {
        assert!(Link::parse(&format!("kade://session/{path}")).is_none());
    }
}

fn snapshot(boot: BootId, revision: u64, sessions: &[(&str, &str)]) -> WorkspaceSnapshot {
    let mut catalog = session::catalog(boot, revision, &json!([]));
    catalog["sessions"] = json!(
        sessions
            .iter()
            .map(|(id, name)| json!({"id": id, "name": name}))
            .collect::<Vec<_>>()
    );
    WorkspaceSnapshot {
        catalog: serde_json::from_value(catalog).unwrap(),
        windows: Vec::new(),
    }
}

#[test]
fn the_same_session_survives_rename_and_reconnect_but_a_replacement_does_not() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let host = Host::directory(fixture.path())?;
    let id: SessionId = WORK.parse().unwrap();
    let boot: BootId = BOOT.parse().unwrap();
    let mut catalog = Workspace::default();

    let first = Arc::new(snapshot(boot, 1, &[(WORK, "Work")]).into());
    assert!(catalog.update(&first).is_some());
    let link = SessionLink::current(&host, &catalog, id).unwrap();
    assert_eq!(
        link.to_string(),
        format!("kade://session/local/{BOOT}/{WORK}")
    );
    assert_eq!(link.resolve(&host, &catalog), Some(id));

    catalog.disconnect();
    assert_eq!(link.resolve(&host, &catalog), None);
    assert!(SessionLink::current(&host, &catalog, id).is_none());
    let renamed = Arc::new(snapshot(boot, 2, &[(WORK, "Renamed")]).into());
    assert!(catalog.update(&renamed).is_some());
    assert_eq!(link.resolve(&host, &catalog), Some(id));

    let replacement = Arc::new(snapshot(boot, 3, &[(OTHER, "Renamed")]).into());
    assert!(catalog.update(&replacement).is_some());
    assert_eq!(link.resolve(&host, &catalog), None);

    let restarted = Arc::new(snapshot(OTHER.parse().unwrap(), 1, &[(WORK, "Work")]).into());
    assert!(catalog.update(&restarted).is_some());
    assert_eq!(link.resolve(&host, &catalog), None);
    assert!(SessionLink::current(&host, &catalog, id).is_some());
    Ok(())
}

#[test]
fn a_remote_link_requires_the_matching_saved_peer() -> Result<()> {
    let url = format!("kade://session/{PEER}/{BOOT}/{WORK}");
    let link = SessionLink::parse(&url).unwrap();
    let saved = SavedHost::try_new(PEER.into(), "Office".into())?;
    let other = SavedHost::try_new(OTHER_PEER.into(), "Office".into())?;
    let access = Access::unrestricted();

    assert!(link.permitted(Some(&saved), &access));
    assert!(!link.permitted(Some(&other), &access));
    assert!(!link.permitted(None, &access));
    assert!(!link.permitted(Some(&saved), &Access::default()));
    Ok(())
}

#[cfg(feature = "visual-tests")]
const EMPTY: &str = "00000000000000000000000000000004";

#[cfg(feature = "visual-tests")]
fn populated_snapshot(boot: BootId) -> WorkspaceSnapshot {
    let panes = json!([
        {"name": "first", "session": OTHER},
        {"name": "work", "session": WORK}
    ]);
    let mut catalog = session::catalog(boot, 1, &panes);
    catalog["sessions"] = json!([
        {"id": OTHER, "name": "First"},
        {"id": WORK, "name": "Work"},
        {"id": EMPTY, "name": "Empty"}
    ]);
    let windows = [("first", OTHER), ("work", WORK)]
        .map(|(name, id)| {
            let block = session::scene_process(name).block;
            serde_json::from_value(json!({
                "id": id, "session": id, "is_active": true, "focused_block_id": block,
                "layout": {"name": name, "blocks": [block], "tree": {"k": "p", "i": 0}}
            }))
            .unwrap()
        })
        .into();
    WorkspaceSnapshot {
        catalog: serde_json::from_value(catalog).unwrap(),
        windows,
    }
}

#[cfg(feature = "visual-tests")]
#[gpui::test]
#[expect(
    clippy::future_not_send,
    reason = "The link opens a GPUI window on the test app's main thread"
)]
async fn a_session_link_shows_only_the_matching_open_machine(cx: &mut gpui::TestAppContext) {
    use crate::hosts::HostDeck;
    use crate::scene;
    use crate::workspace::View;
    use gpui::{px, size};

    let fixture = tempfile::tempdir().unwrap();
    let boots = [OTHER.parse().unwrap(), BOOT.parse().unwrap()];
    let current = [0, 1].map(|index| {
        let host = Host::directory(fixture.path().join(index.to_string())).unwrap();
        (
            host,
            Some("Office".into()),
            View::Scene(scene::Services::default()),
        )
    });
    cx.update(scene::prepare);
    let window = cx.open_window(size(px(1300.), px(780.)), |w, cx| {
        HostDeck::with_views(current, None, w, cx)
    });

    let first_session = OTHER.parse::<SessionId>().unwrap();
    let target_session = WORK.parse::<SessionId>().unwrap();
    let views = cx.update(|cx| {
        let deck = window.read(cx).unwrap();
        let views = deck.machines(cx).cloned().collect::<Vec<_>>();
        assert_eq!(deck.active(cx), views[0]);
        for (view, boot) in views.iter().zip(boots) {
            let snapshot = populated_snapshot(boot);
            let host = Arc::new(snapshot.into());
            view.update(cx, |app, cx| {
                app.apply_catalog(&host, cx);
                assert_eq!(app.workspace.current_tab_session(), Some(first_session));
            });
        }
        views
    });

    let url = format!("kade://session/local/{BOOT}/{WORK}");
    let app = cx.to_async();
    Link::parse(&url).unwrap().show(&app).await.unwrap();

    cx.update(|cx| {
        assert_eq!(window.read(cx).unwrap().active(cx), views[1]);
        let first = &views[0].read(cx).workspace;
        assert_eq!(first.current_tab_session(), Some(first_session));
        assert!(first.preferences().session_scope.is_none());

        let target = &views[1].read(cx).workspace;
        assert_eq!(target.preferences().session_scope, Some(target_session));
        assert_eq!(target.current_tab_session(), Some(target_session));
        assert_eq!(target.catalog().live_version().unwrap().revision, 1);
        assert_eq!(target.catalog().tabs().len(), 2);
        let View::Scene(scene) = target.view() else {
            panic!("Expected a private scene");
        };
        assert!(scene.edit.is_none(), "The link sent a host edit");
    });

    let empty = format!("kade://session/local/{BOOT}/{EMPTY}");
    Link::parse(&empty).unwrap().show(&app).await.unwrap();
    cx.update(|cx| {
        let target = &views[1].read(cx).workspace;
        assert_eq!(
            target.preferences().session_scope,
            Some(EMPTY.parse().unwrap())
        );
        assert!(!target.active_tab_in_scope());
        assert_eq!(target.catalog().tabs().len(), 2, "The link launched a tab");
        views[1].update(cx, |app, _| app.disconnect_catalog());
    });

    assert!(Link::parse(&url).unwrap().show(&app).await.is_err());
    cx.update(|cx| {
        assert_eq!(window.read(cx).unwrap().active(cx), views[1]);
        assert!(
            views[0]
                .read(cx)
                .workspace
                .preferences()
                .session_scope
                .is_none()
        );
    });
}

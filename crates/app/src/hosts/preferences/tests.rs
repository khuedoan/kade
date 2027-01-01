use super::{
    HostId, MAX_WINDOWS, OPEN_HOSTS_FILE, SavedWindow, WindowSet, decode, initial_windows, reopen,
    save_windows, test_host,
};
use crate::connection::Host;
use crate::hosts::WindowSpec;
use crate::resume::ViewPreferences;
use kade_client::api::{session_id, window_id};
use kade_client::connection::{Access, ClientPool};
use serde_json::json;
use std::cell::Cell;
use std::fs;

fn local() -> Host {
    Host::local("test".into(), || unreachable!())
}

#[test]
fn two_windows_on_one_host_keep_independent_filters_and_sidebars() {
    let selected = session_id();
    let hidden = session_id();
    let tab = window_id();
    let scoped = ViewPreferences {
        sidebar_open: false,
        sidebar_collapsed_sessions: [hidden].into(),
        session_scope: Some(selected),
        ..ViewPreferences::default()
    };
    let all = ViewPreferences::default();
    let view = |preferences| {
        let host = local();
        let key = host.identity().to_owned();
        let mut request = WindowSpec::new(vec![(host, None)]);
        request.tab = Some(tab);
        request.views.insert(key, preferences);
        SavedWindow::capture(&request).unwrap()
    };
    let bytes = serde_json::to_vec(&WindowSet::Open(vec![
        view(all.clone()),
        view(scoped.clone()),
    ]))
    .unwrap();
    let restored = reopen(
        decode(&bytes).unwrap(),
        &[],
        || Ok(local()),
        |_| unreachable!(),
    );
    assert_eq!(restored.len(), 2);
    for (window, expected) in restored.iter().zip([all, scoped]) {
        assert_eq!(window.tab, Some(tab));
        assert_eq!(window.views.get(local().identity()), Some(&expected));
    }
}

#[test]
fn reopen_skips_forgotten_and_unopened_machines() {
    let saved = [test_host(0, "open"), test_host(1, "closed")];
    let open = format!("iroh:{}", saved[0].key.id());
    let ids = json!(["iroh:forgotten", "local", open, open]);
    let restored = reopen(
        decode(ids.to_string().as_bytes()).unwrap(),
        &saved,
        || Ok(local()),
        |_| Ok(local()),
    );
    assert_eq!(restored.len(), 1);
    assert!(
        matches!(restored[0].machines.as_slice(), [(first, None), (_, Some(name))] if first.is_this_computer() && name == "open")
    );
}

#[test]
fn restoring_two_views_connects_once_and_never_moves_a_tab_to_another_machine() {
    let saved = [test_host(0, "Studio")];
    let open = format!("iroh:{}", saved[0].key.id());
    let missing = format!("iroh:{}", test_host(1, "Removed").key.id());
    let tab = window_id();
    let records = json!({"open": [
        {"hosts": [missing]},
        {"hosts": [open, open], "tab": tab},
        {"hosts": [missing, open], "tab": tab},
    ]});
    let calls = Cell::new(0);
    let requests = reopen(
        decode(records.to_string().as_bytes()).unwrap(),
        &saved,
        || panic!("no extra local machine"),
        |_| {
            calls.set(calls.get() + 1);
            Ok(local())
        },
    );
    assert_eq!(calls.get(), 1);
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|w| w.machines.len() == 1));
    assert_eq!(requests[0].tab, Some(tab));
    assert_eq!(requests[1].tab, None);
}

#[test]
fn malformed_presentation_keeps_valid_machines_and_bounds_work() {
    let frame = json!({"x":20, "y":-50, "width":821, "height":501, "mode":"fullscreen"});
    let mut broken = frame.clone();
    broken["width"] = json!(0);
    let mut records = vec![json!({"hosts":["local"], "placement":frame}); MAX_WINDOWS + 2];
    records[0] = json!({"hosts":["local"], "placement":broken, "sidebar_width": -15, "tab":"bad"});
    let bytes = serde_json::to_vec(&json!({"open":records})).unwrap();
    let restored = decode(&bytes).unwrap();
    assert_eq!(restored.len(), MAX_WINDOWS);
    assert_eq!(restored[0].placement, None);
    assert_eq!(restored[0].tab, None);
    assert_eq!(restored[0].sidebar_width, None);
    assert!(restored[1].placement.is_some());
    let mixed = br#"{"open":[null,{"hosts":42},{"hosts":["local"]}]}"#;
    let restored = decode(mixed).unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].hosts, [HostId::Local]);
    decode(b"{").expect_err("incomplete JSON");
    decode(br#"{"future":[]}"#).expect_err("unknown file type");
}

#[test]
fn saved_windows_exclude_private_paths_and_labels() {
    let directory = tempfile::tempdir().unwrap();
    let private = Host::directory(directory.path()).unwrap();
    let mut request = WindowSpec::new(vec![(private, Some("Private label".into()))]);
    request.tab = Some(window_id());
    assert!(SavedWindow::capture(&request).is_none());
    request
        .machines
        .push((local(), Some("Visible label".into())));
    let snapshot = WindowSet::Closed(SavedWindow::capture(&request).unwrap());
    let hosts = directory.path().join("hosts");
    save_windows(&hosts, &snapshot).unwrap();
    let file = hosts.join(OPEN_HOSTS_FILE);
    let bytes = fs::read(&file).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        value,
        json!({"closed":{"hosts":["local"], "tab":null, "placement":null, "sidebar_width":null}})
    );
    assert_eq!(decode(&bytes).unwrap().len(), 1);
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(fs::metadata(file).unwrap().permissions().mode() & 0o077, 0);
    }

    let launch = initial_windows(
        vec![local()],
        &ClientPool::default(),
        &Access::unrestricted(),
    )
    .unwrap();
    assert_eq!(launch.windows.len(), 1);
    assert!(launch.directory.is_none());
}

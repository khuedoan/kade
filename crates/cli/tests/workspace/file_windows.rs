use crate::fixture::{self, Host, observe};
use kade_client::api::{close_id, request_id, window_id};
use kade_protocol::BlockId;
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::request::{ApiRequest, WindowRequest};
use kade_protocol::api::window::{FileWindow, SplitAxis};

fn edit(view: &FileWindow, at: CatalogVersion) -> ApiRequest {
    ApiRequest::Window(WindowRequest::Files {
        id: view.id,
        at,
        content: Some(Box::new(view.clone())),
    })
}

fn split(host: &Host) -> FileWindow {
    let tab = host.tab(&fixture::new_tab(window_id()));
    let block = BlockId(request_id().0);
    let mut layout = tab.layout;
    layout.blocks.push(block);
    assert!(layout.tree.split(0, 1, SplitAxis::Horizontal));
    FileWindow {
        id: tab.id,
        session: tab.session,
        revision: 0,
        files: [(block, "/tmp/report.txt".into())].into(),
        layout,
        focused: Some(block),
    }
}

#[test]
fn two_clients_share_files_and_recover_a_file_only_window() {
    let host = Host::persistent();
    let view = split(&host);
    let mut peer = observe(&host.socket);
    let epoch = peer().0.version.epoch;
    let initial = edit(&view, CatalogVersion { epoch, revision: 0 });
    host.edit(&initial);
    let (catalog, _) = peer();
    let [shared] = catalog.file_windows.as_slice() else {
        panic!("missing shared window")
    };
    assert_eq!(shared.layout, view.layout);
    assert_eq!(shared.files, view.files);
    host.reject(&initial);
    let mut updated = shared.clone();
    *updated.files.values_mut().next().unwrap() = "/tmp/second.txt".into();
    host.edit(&edit(
        &updated,
        CatalogVersion {
            epoch,
            revision: shared.revision,
        },
    ));
    assert_eq!(peer().0.file_windows[0].files, updated.files);
    drop(peer);
    let host = host.restart();
    let (catalog, _) = observe(&host.socket)();
    let restored = &catalog.file_windows[0];
    assert_eq!(restored.layout, view.layout);
    assert_eq!(restored.files, updated.files);
    host.reject(&initial);
    let shell = host.process(&host.name(view.layout.blocks[0]));
    host.edit(&ApiRequest::Window(WindowRequest::CloseBlocks {
        client: None,
        source: view.id,
        terminals: vec![shell],
        close: close_id(),
        at: host.version(),
    }));
    let host = host.restart();
    let (catalog, windows) = observe(&host.socket)();
    assert!(!windows.iter().any(|tab| tab.id == view.id));
    let only = &catalog.file_windows[0];
    assert_eq!(only.layout.blocks, [view.focused.unwrap()]);
    assert_eq!(only.files, updated.files);
    host.edit(&ApiRequest::Window(WindowRequest::Files {
        id: view.id,
        at: CatalogVersion {
            epoch: catalog.version.epoch,
            revision: only.revision,
        },
        content: None,
    }));
    assert_eq!(
        observe(&host.socket)().0.file_windows,
        Vec::<FileWindow>::new()
    );
}

#[test]
fn invalid_paths_and_cross_window_references_are_atomic() {
    let host = Host::new();
    let view = split(&host);
    let at = CatalogVersion {
        epoch: host.version().epoch,
        revision: 0,
    };
    let mut invalid = view.clone();
    *invalid.files.values_mut().next().unwrap() = "../no".into();
    host.reject(&edit(&invalid, at));
    invalid = view.clone();
    invalid.layout.blocks[0] = host.process("main").block;
    host.reject(&edit(&invalid, at));
    invalid = view.clone();
    invalid.layout.blocks[1] = invalid.layout.blocks[0];
    host.reject(&edit(&invalid, at));
    assert_eq!(
        observe(&host.socket)().0.file_windows,
        Vec::<FileWindow>::new()
    );
    host.edit(&edit(&view, at));
    host.edit(&fixture::close_tab(&host.socket, view.id));
    assert_eq!(
        observe(&host.socket)().0.file_windows,
        Vec::<FileWindow>::new()
    );
}

#[test]
fn a_terminal_split_updates_the_mixed_tree_and_invalidates_old_edits() {
    let host = Host::new();
    let view = split(&host);
    let epoch = host.version().epoch;
    host.edit(&edit(&view, CatalogVersion { epoch, revision: 0 }));
    let mut peer = observe(&host.socket);
    let revision = peer().0.file_windows[0].revision;
    let shell = host.process(&host.name(view.layout.blocks[0]));
    let tab = host.tab(&fixture::split(
        view.id,
        "second",
        shell,
        SplitAxis::Vertical,
    ));
    let (catalog, _) = peer();
    let mixed = &catalog.file_windows[0];
    assert_eq!(mixed.files, view.files);
    assert_eq!(
        mixed.layout.visible(|id| !mixed.files.contains_key(id)),
        Some(tab.layout)
    );
    assert!(mixed.revision > revision);
    host.reject(&edit(&view, CatalogVersion { epoch, revision }));
}

#[test]
fn file_watches_follow_replacement_recreation_and_reconnect() {
    use kade_client::host::{FileWatch, Host as Client};
    use std::time::{Duration, Instant};
    use std::{fs, thread};

    fn changed(watch: &FileWatch) {
        let start = Instant::now();
        while watch.changes().try_recv().is_err() {
            assert!(start.elapsed() < Duration::from_secs(8), "no file change");
            thread::sleep(Duration::from_millis(10));
        }
    }

    let host = Host::new();
    let client = Client::socket(&host.socket).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("note.md");
    // FSEvents can deliver setup writes after registration. Watch an unchanged file.
    let other = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    fs::write(&path, "first").unwrap();
    let subscribe = || client.watch_file(path.to_str().unwrap().into());
    let first = subscribe();
    let second = subscribe();
    let unrelated = client.watch_file(other.into());
    changed(&first);
    changed(&second);
    changed(&unrelated);
    let temp = directory.path().join("save");
    fs::write(&temp, "other").unwrap();
    fs::rename(temp, &path).unwrap();
    changed(&first);
    changed(&second);
    drop(first);
    fs::remove_file(&path).unwrap();
    changed(&second);
    fs::write(&path, "back").unwrap();
    changed(&second);
    assert!(unrelated.changes().is_empty());
    drop(second);
    let second = subscribe();
    changed(&second);
    let _restarted = host.restart();
    changed(&second);
    changed(&unrelated);
    fs::write(path, "again").unwrap();
    changed(&second);
}

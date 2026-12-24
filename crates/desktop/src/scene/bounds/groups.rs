//! Session and tab controls use the target row, even when another tab is active.

use super::{Builtin, HostEvent, REFRESH, Workspace, accessible_labels};
use crate::actions::{Command, DirectoryAction, Page, SessionTabs};
use crate::onboarding::{Guide, Topic};
use crate::session::{Event, TEST_BOOT, refused, test_session};
use gpui::{Modifiers, MouseButton, Pixels, Point, TestAppContext, point, px, size};
use kade_client::session::structure::Rejection;
use kade_protocol::api::client::ClientAction;
use kade_protocol::api::session::SessionView;
use kade_protocol::{SessionId, WindowId};
use std::array;

fn save(desk: &mut Workspace, name: &str) {
    let request = desk.cx.update(|_, cx| {
        desk.driver
            .desktop
            .read(cx)
            .workspace
            .catalog()
            .pending_session()
            .expect("submitted session edit")
            .clone()
    });
    let saved = SessionView {
        id: request.id(),
        name: name.into(),
    };
    desk.catalog(|_, next| {
        if request.creates_session() {
            next.catalog.sessions.push(saved.clone());
        } else {
            let session = next
                .catalog
                .sessions
                .iter_mut()
                .find(|s| s.id == saved.id)
                .expect("existing session");
            *session = saved.clone();
        }
    });
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            app.update_event(
                Event::SessionSaved {
                    request,
                    result: Ok(saved),
                },
                cx,
            );
        });
    });
    desk.refresh(REFRESH);
}

fn context_menu(desk: &mut Workspace, position: Point<Pixels>) {
    desk.cx
        .simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
    desk.cx
        .simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
    desk.refresh(REFRESH);
}

fn menu(desk: &mut Workspace) -> SessionId {
    let position = point(px(100.), desk.bounds("toggle-group").center().y);
    context_menu(desk, position);
    desk.cx.update(|window, cx| {
        let app = desk.driver.desktop.read(cx);
        let palette = app.overlay.palette.as_ref().expect("session menu");
        let Page::SidebarActions { anchor, .. } = &palette.page else {
            panic!("wrong menu");
        };
        assert_eq!(*anchor, position, "menu opened away from the click");
        let items = app.palette_items(palette, window, cx);
        let [
            (Command::NewSessionTab(tab), ..),
            (Command::EditSession(edited), ..),
            (scope, ..),
            tail @ ..,
        ] = items.as_slice()
        else {
            panic!(
                "expected new tab, rename, scope and close, got {:?}",
                items.iter().map(|(_, name, _)| name).collect::<Vec<_>>()
            );
        };
        assert_eq!(tab, edited, "menu mixes two sessions");
        #[cfg(target_os = "macos")]
        let tail = {
            let [(Command::CopySessionLink(link), ..), rest @ ..] = tail else {
                panic!("expected a session link");
            };
            assert_eq!(tab, link, "link targets a different session");
            rest
        };
        let [(Command::CloseListedSession(closed), ..)] = tail else {
            panic!("expected to close the selected session");
        };
        assert_eq!(tab, closed, "close targets a different session");
        if app.workspace.preferences().session_scope.as_ref() == Some(tab) {
            assert!(
                matches!(scope, Command::ShowAllTabs),
                "cannot clear the scope"
            );
        } else {
            assert!(
                matches!(scope, Command::BrowseSession(id) if id == tab),
                "cannot scope the clicked session"
            );
        }
        *tab
    })
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn copy_session_link_from_the_sidebar_menu(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.group_main();
    let session = menu(&mut desk);
    desk.cx.simulate_keystrokes("down down down enter");
    desk.refresh(REFRESH);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        let text = app.workspace.view().read_clipboard(cx).unwrap().text();
        let boot = app.workspace.catalog().live_epoch().unwrap();
        assert_eq!(text, Some(format!("kade://session/local/{boot}/{session}")));
    });
}

#[gpui::test]
fn session_actions_follow_the_clicked_row_and_cannot_remove_a_nonempty_session(
    cx: &mut TestAppContext,
) {
    let mut desk = Workspace::open(cx);
    desk.group_main();
    let start = desk.state();
    let original = desk.bounds("pane-header-1");
    let session = menu(&mut desk);
    assert_eq!(desk.bounds("pane-header-1"), original);
    desk.cx.simulate_keystrokes("escape");
    desk.refresh(REFRESH);
    assert_eq!(desk.state().focus, start.focus);
    assert_eq!(desk.state().tabs, 1);

    assert_eq!(menu(&mut desk), session);
    desk.cx.simulate_keystrokes("enter");
    desk.refresh(REFRESH);
    assert_eq!(desk.state().tabs, 2);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.tabs().current().session, Some(session));
        assert!(app.overlay.palette.is_none());
    });
}

#[gpui::test]
fn rename_and_scope_apply_to_the_selected_session(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.group_main();
    desk.cx.simulate_accessibility_activation();
    let tab = desk.state().tab;
    let session = menu(&mut desk);
    desk.cx.simulate_keystrokes("down enter");
    desk.refresh(REFRESH);
    desk.cx.simulate_keystrokes("enter");
    desk.refresh(REFRESH);
    assert!(
        accessible_labels(&mut desk, false).contains(&Rejection::InvalidSessionName.to_string())
    );

    desk.cx.simulate_keystrokes("a p i enter");
    save(&mut desk, "api");
    desk.refresh(REFRESH);
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        assert_eq!(app.workspace.catalog().session_name(session), Some("api"));
    });

    for expected in [Some(session), None] {
        assert_eq!(menu(&mut desk), session);
        desk.cx.simulate_keystrokes("down down enter");
        desk.refresh(REFRESH);
        desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            assert_eq!(app.workspace.preferences().session_scope, expected);
            if expected.is_some() {
                assert!(app.overlay.palette.is_none());
            } else {
                let picker = app
                    .overlay
                    .palette
                    .as_ref()
                    .expect("All tabs opens the picker");
                assert!(matches!(picker.page, Page::Tabs { .. }));
            }
        });
        assert_eq!(desk.state().tab, tab);
    }
}

#[gpui::test]
fn a_session_can_move_both_ways_without_changing_the_active_tab(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.group_main();
    let first = point(px(100.), desk.bounds("toggle-group").center().y);
    desk.act(Builtin::NewSession);
    desk.cx.simulate_keystrokes("a p i enter");
    save(&mut desk, "api");
    desk.refresh(REFRESH);
    let active = desk.state();
    assert_eq!(active.tabs, 2);
    desk.reply(active.focus.unwrap(), HostEvent::Ready);
    desk.refresh(REFRESH);

    let second = point(px(100.), desk.bounds("toggle-group").center().y);
    assert!(first.y < second.y);
    for (row, target) in [(second, 0), (first, 1)] {
        context_menu(&mut desk, row);
        desk.cx.update(|window, cx| {
            let app = desk.driver.desktop.read(cx);
            let palette = app.overlay.palette.as_ref().unwrap();
            let items = app.palette_items(palette, window, cx);
            let (Command::OrderSession(id, step), ..) = items[3] else {
                panic!("expected session order command")
            };
            let sessions = app.workspace.catalog().live_sessions().unwrap();
            assert_eq!(id, sessions[1 - target].id);
            assert_eq!(step, if target == 0 { -1 } else { 1 });
        });
        desk.cx.simulate_keystrokes("down down down enter");
        desk.catalog(|_, next| next.catalog.sessions.swap(0, 1));
        desk.refresh(REFRESH);
        desk.cx.update(|_, cx| {
            let app = desk.driver.desktop.read(cx);
            let entries = app.workspace.catalog().live_sessions().unwrap();
            assert_eq!(entries[target].name, "api");
            assert_eq!(
                app.workspace.tabs().current().session,
                Some(entries[target].id)
            );
        });
        assert_eq!(desk.state().tab, active.tab);
    }
}

#[gpui::test]
fn move_tab_later_uses_its_session_when_the_host_interleaves_tabs(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let first = desk.state().tab;
    let [other, last] = array::from_fn(|_| {
        desk.act(Builtin::NewTab);
        let state = desk.state();
        desk.reply(state.focus.unwrap(), HostEvent::Ready);
        state.tab
    });

    desk.catalog(|_, snapshot| {
        let scope = Some(snapshot.catalog.sessions[0].id);
        for tab in &mut snapshot.windows {
            if tab.id == other {
                tab.focus.is_active = true;
                continue;
            }
            tab.session = scope;
            for pane in &mut snapshot.catalog.terminals {
                if tab.layout.blocks.contains(&pane.block_id) {
                    pane.session = scope;
                }
            }
        }
        snapshot.windows.swap(1, 2);
    });
    desk.cx.update(|window, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert!(app.try_run(&Command::OpenTab(first), window, cx));
        });
    });
    assert_eq!(desk.state().tab, first);
    desk.act(Builtin::MoveTabLater);

    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, _| {
            let mut host_order = app.workspace.catalog().tabs().to_vec();
            host_order.swap(1, 2);
            assert_eq!(
                host_order.iter().map(|tab| tab.id).collect::<Vec<_>>(),
                [first, other, last],
            );
            assert!(app.workspace.take_scene_move(&mut host_order));
            assert_eq!(
                host_order.iter().map(|tab| tab.id).collect::<Vec<_>>(),
                [other, last, first],
            );
        });
    });
}

#[gpui::test(iterations = 3)]
fn adding_a_session_tab_and_opening_its_actions_preserves_the_selected_row(
    cx: &mut TestAppContext,
) {
    for icons in [true, false] {
        let settings = format!("return {{ workspace = {{ tab_icons = {icons} }} }}");
        let mut desk = Workspace::with_settings(cx, &settings);
        desk.group_main();
        let previous = desk.state().tab;
        let first = desk.bounds("tab-options").center();
        let add = desk.bounds("add").center();
        desk.cx.simulate_mouse_move(add, None, Modifiers::none());
        desk.refresh(REFRESH);
        desk.cx.simulate_click(add, Modifiers::none());
        desk.refresh(REFRESH);
        let selected = desk.state();
        assert_eq!(selected.tabs, 2);
        assert_ne!(selected.tab, previous);
        desk.reply(selected.focus.unwrap(), HostEvent::Ready);
        desk.refresh(REFRESH);

        let trigger = desk.bounds("tab-options").center();
        desk.cx
            .simulate_mouse_move(trigger, None, Modifiers::none());
        desk.refresh(REFRESH);
        desk.cx.simulate_click(trigger, Modifiers::none());
        desk.refresh(REFRESH);
        assert_tab_menu(&mut desk, selected.tab);
        desk.cx.simulate_keystrokes("escape");
        desk.refresh(REFRESH);

        let older = point(px(100.), first.y);
        context_menu(&mut desk, older);
        assert_tab_menu(&mut desk, previous);
        assert_eq!(desk.state().tab, selected.tab);
    }
}

#[gpui::test(iterations = 3)]
fn right_clicking_the_compact_selector_opens_actions_for_the_active_tab(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.group_main();
    let first = desk.state().tab;
    desk.act(Builtin::NewTab);
    let pane = desk.state().focus.unwrap();
    desk.reply(pane, HostEvent::Ready);
    desk.cx.simulate_resize(size(px(650.), px(720.)));
    desk.refresh(REFRESH);

    let selected = desk.state();
    assert_ne!(selected.tab, first);
    let selector = desk.bounds("tab-selector");
    let position = selector.center();
    desk.cx
        .simulate_mouse_down(position, MouseButton::Right, Modifiers::none());
    desk.refresh(REFRESH);
    assert_tab_menu(&mut desk, selected.tab);

    desk.cx
        .simulate_mouse_up(position, MouseButton::Right, Modifiers::none());
    desk.refresh(REFRESH);
    assert_tab_menu(&mut desk, selected.tab);
    desk.cx.simulate_keystrokes("escape");
    desk.refresh(REFRESH);
    let restored = desk.state();
    assert_eq!(restored.tab, selected.tab);
    assert_eq!(restored.focus, selected.focus);
    assert_eq!(restored.panes[0].tile, selected.panes[0].tile);
    assert_eq!(desk.bounds("tab-selector"), selector);
    desk.cx
        .update(|_, cx| assert!(desk.driver.desktop.read(cx).overlay.palette.is_none()));
}

fn assert_tab_menu(desk: &mut Workspace, expected: WindowId) {
    desk.cx.update(|_, cx| {
        let app = desk.driver.desktop.read(cx);
        let menu = app.overlay.palette.as_ref().expect("tab menu");
        let Page::TabActions { target, .. } = &menu.page else {
            panic!("expected tab actions");
        };
        let index = app
            .workspace
            .tabs()
            .position(target.id)
            .expect("target is open");
        assert_eq!(
            app.workspace.tabs()[index].id,
            expected,
            "actions targeted the wrong tab"
        );
    });
}

#[gpui::test]
fn a_late_save_cannot_change_the_selected_session(cx: &mut TestAppContext) {
    use crate::actions::Palette;
    use kade_client::session::SessionEdit;

    let mut desk = Workspace::open(cx);
    desk.group_main();
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let edit = || SessionEdit::create(TEST_BOOT, Some("Late".into()));
            let saved = |request: SessionEdit| Event::SessionSaved {
                result: Ok(SessionView {
                    id: request.id(),
                    name: "Late".into(),
                }),
                request,
            };
            app.workspace
                .create_session(&mut app.input, Some("Late".into()), None)
                .unwrap();
            let pending = app.workspace.catalog().pending_session().unwrap().clone();
            let before = app.workspace.preferences().session_scope;
            app.update_event(saved(edit()), cx);
            assert_eq!(app.workspace.preferences().session_scope, before);
            assert!(app.workspace.catalog().pending_session().is_some());
            app.show_session(before, cx);
            app.update_event(saved(pending), cx);
            assert_eq!(app.workspace.preferences().session_scope, before);

            for success in [true, false] {
                app.workspace
                    .create_session(&mut app.input, Some("Late".into()), None)
                    .unwrap();
                let pending = app.workspace.catalog().pending_session().unwrap().clone();
                app.overlay.open_palette(
                    &mut app.workspace,
                    &mut app.input,
                    Palette::new(Page::GettingStarted(Guide::Topic(Topic::Home))),
                );
                let event = if success {
                    saved(pending)
                } else {
                    Event::SessionSaved {
                        request: pending,
                        result: Err(refused("late reply")),
                    }
                };
                app.update_event(event, cx);
                assert!(matches!(
                    app.overlay.palette.as_ref().map(|palette| &palette.page),
                    Some(Page::GettingStarted(Guide::Topic(Topic::Home)))
                ));
                assert_eq!(app.workspace.preferences().session_scope, before);
            }

            app.workspace
                .create_session(&mut app.input, Some("Late".into()), None)
                .unwrap();
            let pending = app.workspace.catalog().pending_session().unwrap().clone();
            app.update_event(Event::CatalogUnavailable, cx);
            app.update_event(saved(pending), cx);
            assert_eq!(app.workspace.preferences().session_scope, before);
        });
    });
}

#[gpui::test]
fn stale_session_commands_keep_the_palette_open_and_cached_tabs_can_still_open(
    cx: &mut TestAppContext,
) {
    let mut desk = Workspace::open(cx);
    let start = desk.state().tab;
    desk.act(Builtin::OpenCommandPalette);

    let removed = desk.cx.update(|w, cx| {
        let app = desk.driver.desktop.read(cx);
        let session = app.workspace.catalog().live_sessions().unwrap()[0].id;
        let assign = Command::AssignTabSession(SessionTabs::Active(start), Some(session));
        assert!(app.can_run(&assign, w));
        session
    });
    let assign = Command::AssignTabSession(SessionTabs::Active(start), Some(removed));
    desk.catalog(|_, next| {
        next.catalog.sessions[0] = SessionView {
            id: test_session("Replacement"),
            name: "Replacement".into(),
        };
    });

    desk.cx.update(|w, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let native = Command::BrowseDirectory(DirectoryAction::Copy, "~".into());
            assert!(!app.can_run(&native, w));
            assert!(!app.try_run(&native, w, cx));
            let disallowed = ClientAction::Do {
                name: "block.close".into(),
            };
            assert!(app.client_request(disallowed, w, cx).is_err());

            let edit = Command::EditSession(removed);
            assert!(!app.can_run(&edit, w));
            assert!(!app.try_run(&edit, w, cx));
            assert!(!app.can_run(&assign, w));
            assert!(!app.try_run(&assign, w, cx));
            assert!(matches!(
                app.overlay.palette.as_ref().map(|p| &p.page),
                Some(Page::Commands(_))
            ));

            let close = Command::CloseListedTab(start);
            let open = Command::OpenTab(start);
            assert!(app.can_run(&close, w));
            assert!(app.can_run(&open, w));

            app.update_event(Event::CatalogUnavailable, cx);
            assert!(!app.can_run(&close, w));
            assert!(!app.try_run(&close, w, cx));
            assert!(app.overlay.palette.is_some());
            assert!(app.can_run(&open, w));
            assert!(matches!(
                app.overlay.palette.as_ref().map(|p| &p.page),
                Some(Page::Commands(_))
            ));
            assert!(app.try_run(&open, w, cx));
            assert!(app.overlay.palette.is_none());
            assert_eq!(app.workspace.tabs().current().id, start);
        });
    });
}

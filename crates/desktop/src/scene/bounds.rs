//! Inspect real layout bounds after input, at each refresh and after a late reply.

mod close;
mod compact;
mod fields;
mod file_panes;
mod file_playback;
mod files;
mod groups;
#[cfg(target_os = "macos")]
mod handoff;
mod host;
mod keyboard;
mod managed_split;
#[cfg(target_os = "macos")]
mod menus;
mod pointer;
mod rename;
mod shortcuts;
mod sidebar;
mod split;
mod tab_edits;

use super::{self as scene, Builtin, Driver, HostEvent, State, TerminalEvent};
use crate::session::Event;
use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext, px, size};
use kade_client::PaneId;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::window::SplitDirection;
use std::time::Duration;

const REFRESH: Duration = Duration::from_nanos(4_166_667);

struct Workspace {
    cx: VisualTestContext,
    driver: Driver,
}

impl Workspace {
    fn open(cx: &mut TestAppContext) -> Self {
        Self::with_settings(cx, "return {}")
    }

    fn with_settings(cx: &mut TestAppContext, settings: &str) -> Self {
        cx.update(scene::prepare);
        cx.update(|cx| scene::configure(settings, cx).expect("valid workspace configuration"));
        let root = cx.open_window(size(px(1300.), px(780.)), scene::new);
        Self::from_root(cx, root)
    }

    fn from_root(cx: &TestAppContext, root: gpui::WindowHandle<scene::Workspace>) -> Self {
        let driver = cx.update(|cx| root.read(cx).expect("open desktop").driver(cx));
        let cx = VisualTestContext::from_window(root.into(), cx);

        let mut window = Self { cx, driver };
        if window.state().focus.is_none() {
            window
                .cx
                .update(|_, cx| window.driver.desktop.update(cx, scene::connect));
        }
        let first = window.state().focus.expect("initial pane");
        window.reply(first, HostEvent::Ready);
        window.refresh(Duration::ZERO);

        window
    }

    fn refresh(&mut self, delay: Duration) {
        self.cx.executor().advance_clock(delay);
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn state(&mut self) -> State {
        self.cx.update(|window, cx| self.driver.state(window, cx))
    }

    fn bounds(&mut self, id: &'static str) -> Bounds<Pixels> {
        self.cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
    }

    fn act(&mut self, action: Builtin) {
        self.cx
            .update(|window, cx| self.driver.command(action, window, cx));
        self.refresh(Duration::ZERO);
    }

    fn reply(&mut self, pane: PaneId, event: HostEvent) {
        self.cx.update(|_, cx| {
            if matches!(event, HostEvent::Ready) {
                let app = self.driver.desktop.read(cx);
                if app
                    .workspace
                    .catalog()
                    .pane(&app.workspace.panes()[&pane].resource)
                    .is_none()
                    && app
                        .workspace
                        .catalog()
                        .write_in_flight(app.workspace.tabs().current().id)
                        .is_some()
                {
                    self.driver
                        .confirm_layout(cx)
                        .expect("confirm scene launch");
                }
            }
            self.driver
                .apply(pane, event, cx)
                .expect("host event on an open pane");
        });
    }

    fn catalog(&mut self, change: impl FnOnce(&super::Desktop, &mut WorkspaceSnapshot)) {
        self.cx.update(|_, cx| {
            self.driver.desktop.update(cx, |app, cx| {
                let current = app
                    .workspace
                    .catalog()
                    .workspace()
                    .expect("connected scene");
                let mut next = WorkspaceSnapshot::clone(current);
                next.catalog.version.revision += 1;
                change(app, &mut next);
                app.update_event(Event::Catalog(next), cx);
            });
        });
        self.refresh(REFRESH);
    }

    fn group_main(&mut self) {
        self.catalog(|_, snapshot| {
            let session = Some(snapshot.catalog.sessions[0].id);
            snapshot.catalog.terminals[0].session = session;
            snapshot.windows[0].session = session;
        });
    }

    fn take_resize(&mut self, pane: PaneId) -> scene::GridSize {
        let requested = self
            .cx
            .update(|_, cx| self.driver.drain(pane, cx).expect("live editor"))
            .into_iter()
            .filter_map(|input| match input {
                scene::Input::Fit(grid) => Some(grid.into()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let [target] = requested[..] else {
            panic!("expected one resize, got {requested:?}")
        };
        target
    }

    fn split(&mut self) {
        self.act(Builtin::Split(SplitDirection::Right));
        let other = self.state().focus.expect("split selects the new pane");
        self.reply(other, HostEvent::Ready);
        self.refresh(Duration::ZERO);
    }

    fn open_editors(&mut self) {
        self.split();
        for pane in self.state().panes {
            let size = TerminalEvent::Resized(pane.grid.try_into().expect("valid pane grid"));
            self.reply(pane.id, HostEvent::Terminal(size));

            let full_screen = TerminalEvent::Output(b"\x1b[?1049h\x1b[Heditor".to_vec());
            self.reply(pane.id, HostEvent::Terminal(full_screen));
        }
        self.refresh(Duration::ZERO);
    }
}

#[gpui::test(iterations = 8)]
fn zoom_and_restore_move_the_header_before_a_silent_editor_replies(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let full = desk.bounds("pane-header-1");
    desk.open_editors();
    let left = desk.bounds("pane-header-1");
    let right = desk.bounds("pane-header-2");
    let button = desk.bounds("pane-menu-2");
    let size = desk.state().panes[1].grid;

    for count in [1, 8] {
        desk.act(Builtin::ZoomOrRestorePane);
        for step in 0..count {
            assert!(
                desk.cx.debug_bounds("pane-header-1").is_none(),
                "old split at {step}"
            );
            assert_eq!(desk.bounds("pane-header-2"), full);
            assert_eq!(desk.bounds("pane-menu-2"), button);
            assert_eq!(desk.state().panes[0].frame_grid, Some(size));
            desk.refresh(REFRESH);
        }

        desk.act(Builtin::ZoomOrRestorePane);
        for _ in 0..8 {
            assert_eq!(desk.bounds("pane-header-1"), left);
            assert_eq!(desk.bounds("pane-header-2"), right);
            assert_eq!(desk.bounds("pane-menu-2"), button);
            desk.refresh(REFRESH);
        }
    }
}

#[gpui::test(iterations = 4)]
fn ready_and_output_keep_the_new_controls_in_place(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    let sidebar = desk.bounds("sidebar");
    desk.cx.simulate_keystrokes("alt-enter");
    desk.refresh(Duration::ZERO);
    let pane = desk.state().focus.unwrap();
    let controls = [
        "pane-header-2",
        "zoom-pane",
        "pane-menu-2",
        "split-right",
        "split-down",
        "float-pane",
        "close-pane",
    ];

    let positions: Vec<_> = controls.iter().map(|id| desk.bounds(id)).collect();
    for step in 0..12 {
        match step {
            2 => desk.reply(pane, HostEvent::Ready),
            4 => desk.reply(
                pane,
                HostEvent::Terminal(TerminalEvent::Output(b"\x1b]2;Change title\x07> ".to_vec())),
            ),
            _ => (),
        }
        desk.refresh(REFRESH);

        for (&id, &expected) in controls.iter().zip(&positions) {
            assert_eq!(desk.bounds(id), expected, "step {step}, {id}");
        }
        assert_eq!(desk.bounds("sidebar"), sidebar);
    }
}

#[gpui::test(iterations = 3)]
fn find_follows_the_width_threshold_in_both_directions(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.split();
    desk.cx.simulate_keystrokes("ctrl-shift-f a b");
    desk.refresh(Duration::ZERO);

    let threshold = 420.;
    let header = desk.bounds("pane-header-2");
    let border = 2.;
    let midpoint = 2_f32.mul_add(threshold - f32::from(header.size.width) - border, 1300.);
    for offset in [2., 0., -2., -8., 0., 4., -2.] {
        let width = px(midpoint + offset);
        desk.cx.simulate_resize(size(width, px(780.)));
        desk.refresh(Duration::ZERO);

        let header = desk.bounds("pane-header-2");
        let query = desk.bounds("find-query");
        let close = desk.bounds("find-close");
        let more = desk.bounds("pane-menu-2");
        let expected = f32::from(header.size.width) + border >= threshold;
        let inline = query.top() < header.bottom();
        assert_eq!(inline, expected, "header {header:?}, Find {query:?}");
        assert!(query.size.width > px(0.));
        assert!(query.right() <= desk.bounds("find-previous").left());
        assert!(desk.bounds("find-next").right() <= close.left());
        assert!(!close.intersects(&more));
        assert!(close.right() <= width);
        assert_eq!(desk.state().find.as_deref(), Some("ab"));

        desk.refresh(REFRESH);
        assert_eq!(desk.bounds("find-query"), query);
        assert_eq!(desk.bounds("pane-menu-2"), more);
    }

    desk.cx.simulate_keystrokes("escape");
    desk.refresh(Duration::ZERO);
    assert!(desk.cx.debug_bounds("find-query").is_none());
}

fn check_overlay(desk: &mut Workspace) {
    desk.act(Builtin::FindTerminalText);
    let query = desk.bounds("find-query");
    let close = desk.bounds("find-close");
    let start = gpui::point(px(1040.), px(20.));

    for point in [start, query.center(), close.center(), start] {
        desk.cx
            .simulate_mouse_move(point, None, gpui::Modifiers::default());
        for _ in 0..3 {
            desk.refresh(REFRESH);
            assert_eq!(desk.bounds("find-query"), query, "query moved at {point:?}");
            assert_eq!(
                desk.bounds("find-close"),
                close,
                "dismiss target moved at {point:?}"
            );
            if let Some(menu) = desk.cx.debug_bounds("pane-menu-2") {
                assert!(!menu.intersects(&close), "Find covers the pane menu");
            }
        }
    }

    desk.cx
        .simulate_click(close.center(), gpui::Modifiers::default());
    desk.refresh(REFRESH);
    assert!(
        desk.state().find.is_none(),
        "clicking Close must dismiss Find"
    );
}

#[gpui::test(iterations = 3)]
fn revealing_a_header_leaves_find_clickable_in_focus_mode(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(
        cx,
        "return { workspace = { pane_headers = false, reveal_header_on_hover = true } }",
    );
    desk.split();
    check_overlay(&mut desk);

    desk.act(Builtin::ToggleFocusMode);
    check_overlay(&mut desk);
}

#[gpui::test(iterations = 3)]
fn find_clears_the_controls_on_a_short_bottom_split(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.act(Builtin::Split(SplitDirection::Down));
    let pane = desk.state().focus.unwrap();
    desk.reply(pane, HostEvent::Ready);

    desk.cx.simulate_resize(size(px(1200.), px(126.)));
    desk.refresh(Duration::ZERO);
    check_overlay(&mut desk);
}

#[gpui::test(iterations = 4)]
fn editor_text_changes_on_a_complete_reply_or_the_deadline(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.open_editors();
    let editor = desk.state().focus.unwrap();

    for delay in [19, 20, 21] {
        let previous = desk.state().panes.last().unwrap().grid;
        desk.cx
            .update(|_, cx| desk.driver.drain(editor, cx).unwrap());
        desk.act(Builtin::ZoomOrRestorePane);

        let target = desk.take_resize(editor);
        assert_ne!(previous, target);

        desk.reply(
            editor,
            HostEvent::Terminal(TerminalEvent::Resized(target.try_into().unwrap())),
        );
        desk.refresh(Duration::ZERO);
        for elapsed in 0..=22 {
            if elapsed == delay {
                let update = TerminalEvent::Output(b"\x1b[Hredrawn".to_vec());
                desk.reply(editor, HostEvent::Terminal(update));
                desk.refresh(Duration::ZERO);
            }
            let frame = desk.state().panes.last().unwrap().frame_grid;
            let expected = if elapsed < delay.min(20) {
                previous
            } else {
                target
            };
            assert_eq!(frame, Some(expected), "reply {delay}, elapsed {elapsed}");
            desk.refresh(Duration::from_millis(1));
        }
    }
}

#[gpui::test(iterations = 3)]
fn float_and_dock_change_surface_without_waiting_for_the_host(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.open_editors();
    let before = desk.bounds("pane-header-2");

    desk.act(Builtin::FloatOrDockPane);
    assert!(desk.state().panes.iter().any(|pane| pane.floating));
    let floated = desk.bounds("pane-header-2");
    assert_ne!(floated, before);

    for _ in 0..7 {
        desk.refresh(REFRESH);
        assert_eq!(desk.bounds("pane-header-2"), floated);
    }

    desk.act(Builtin::FloatOrDockPane);
    assert!(!desk.state().panes.iter().any(|pane| pane.floating));
    assert_eq!(desk.bounds("pane-header-2"), before);
    for _ in 0..7 {
        desk.refresh(REFRESH);
        assert_eq!(desk.bounds("pane-header-2"), before);
    }
}

#[gpui::test(iterations = 3)]
fn the_header_stays_open_above_its_own_hitbox(cx: &mut TestAppContext) {
    let mut desk = Workspace::with_settings(
        cx,
        "return { workspace = { pane_headers = false, reveal_header_on_hover = true } }",
    );
    desk.split();

    for x in [920., 1090., 840.] {
        let pointer = gpui::point(px(x), px(19.));
        desk.cx
            .simulate_mouse_move(pointer, None, gpui::Modifiers::default());
        for _ in 0..3 {
            desk.refresh(REFRESH);
            assert!(desk.bounds("pane-header-2").contains(&pointer));
        }
    }

    desk.cx.simulate_mouse_move(
        gpui::point(px(430.), px(90.)),
        None,
        gpui::Modifiers::default(),
    );
    desk.refresh(REFRESH);
    assert!(desk.cx.debug_bounds("pane-header-2").is_none());
    assert!(desk.cx.debug_bounds("pane-header-1").is_some());
}

#[gpui::test]
fn the_tab_list_replays_until_accessibility_is_active(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.cx.update(|window, cx| {
        assert!(!window.is_a11y_active());
        let root = window
            .root::<scene::Workspace>()
            .flatten()
            .expect("workspace");
        drop(root.read(cx).take_surface_paints(cx));

        window.refresh();
        window.draw(cx).clear(cx);
        assert!(root.read(cx).take_surface_paints(cx).tab_lists > 0);

        window.draw(cx).clear(cx);
        assert_eq!(root.read(cx).take_surface_paints(cx).tab_lists, 0);
    });
}

fn accessible_nodes(desk: &mut Workspace, repaint: bool) -> serde_json::Value {
    let tree = desk.cx.update(|window, cx| {
        if repaint {
            window.refresh();
        }

        window.draw(cx).clear(cx);
        window
            .debug_a11y_tree_json()
            .expect("accessibility enabled")
    });

    serde_json::from_str(&tree).expect("GPUI accessibility tree")
}

fn accessible_labels(desk: &mut Workspace, repaint: bool) -> Vec<String> {
    accessible_nodes(desk, repaint)["nodes"]
        .as_object()
        .expect("accessibility nodes")
        .values()
        .filter_map(|node| node["aria"]["label"].as_str())
        .map(str::to_owned)
        .collect()
}

#[gpui::test]
fn cached_rows_retain_accessible_names(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.cx.simulate_accessibility_activation();

    for repaint in [false, true, false, false] {
        let labels = accessible_labels(&mut desk, repaint);
        for label in ["Development", "New tab in Development", "Main"] {
            assert!(
                labels.iter().any(|text| text == label),
                "missing {label} after repaint={repaint}: {labels:?}"
            );
        }
    }
}

#[gpui::test]
fn reported_paths_update_live_tab_labels(cx: &mut TestAppContext) {
    let mut desk = Workspace::open(cx);
    desk.cx.simulate_accessibility_activation();
    let id = desk.state().focus.expect("initial terminal");

    for (report, expected) in [
        ("file:///tmp/project%20one", "project one"),
        ("file:///tmp/two", "two"),
        ("file://foreign/tmp/stale", "Main"),
    ] {
        let event = TerminalEvent::Output(format!("\x1b]7;{report}\x07").into_bytes());
        desk.reply(id, HostEvent::Terminal(event));
        desk.refresh(Duration::ZERO);

        let labels = accessible_labels(&mut desk, false);
        assert!(
            labels.iter().any(|text| text == expected),
            "expected {expected} in {labels:?}"
        );
        assert!(!labels.iter().any(|text| text.contains("stale")));
    }

    desk.act(Builtin::RenameTab);
    desk.cx.simulate_keystrokes("ctrl-a p i n enter");
    desk.catalog(|_, snapshot| {
        let tab = &mut snapshot.windows[0].layout;
        tab.name = "pin".into();
        tab.automatic_name = false;
    });
    let event = TerminalEvent::Output(b"\x1b]7;file:///tmp/other\x07".to_vec());
    desk.reply(id, HostEvent::Terminal(event));
    desk.refresh(REFRESH);
    let labels = accessible_labels(&mut desk, false);
    assert!(
        labels.iter().any(|label| label == "pin /tmp/other"),
        "{labels:?}"
    );

    desk.act(Builtin::RenameTab);
    desk.refresh(REFRESH);
    assert!(
        accessible_labels(&mut desk, false)
            .iter()
            .any(|label| label == "Restore Default Title")
    );
    desk.cx.simulate_keystrokes("enter");
    desk.catalog(|_, snapshot| {
        let tab = &mut snapshot.windows[0].layout;
        tab.name = "Main".into();
        tab.automatic_name = true;
    });
    desk.refresh(REFRESH);
    let automatic = desk.cx.update(|_, cx| {
        let tab = desk.driver.desktop.read(cx).workspace.tabs().current();
        assert!(tab.automatic_name);
        tab.name.clone()
    });
    desk.act(Builtin::RenameTab);
    desk.cx.simulate_keystrokes("enter");
    desk.refresh(REFRESH);
    desk.cx.update(|_, cx| {
        assert_eq!(
            desk.driver.desktop.read(cx).workspace.tabs().current().name,
            automatic
        );
    });
}

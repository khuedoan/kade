//! Dragging a host or filtering either sidebar list must preserve the active terminal.

use super::{REFRESH, Workspace, scene};
use crate::actions::Command;
use crate::components::chrome::metrics;
use crate::connection::Host;
use crate::hosts::HostViewId;
use crate::session::TEST_BOOT;
use crate::workspace::View;
use gpui::{Modifiers, TestAppContext, point, px, size};

fn pair(cx: &mut TestAppContext, icons: bool) -> Workspace {
    with_hosts(cx, [scene::local_host(), scene::local_host()], icons)
}

pub(super) fn with_hosts<const N: usize>(
    cx: &mut TestAppContext,
    hosts: [Host; N],
    icons: bool,
) -> Workspace {
    cx.update(scene::prepare);
    let settings = format!("return {{ workspace = {{ tab_icons = {icons} }} }}");
    cx.update(|cx| scene::configure(&settings, cx).expect("host icon setting"));

    let root = cx.open_window(size(px(1300.), px(780.)), |window, cx| {
        let views = hosts.map(|host| (host, None, View::Scene(scene::Services::default())));
        scene::Workspace::with_views(views, None, window, cx)
    });
    Workspace::from_root(cx, root)
}

fn order(desk: &mut Workspace) -> Vec<HostViewId> {
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert!(
                app.machines.is_visible_host(cx),
                "pressing the grip switched hosts"
            );
            app.host_views(cx).map(|(id, _)| id).collect()
        })
    })
}

#[gpui::test(iterations = 3)]
fn a_drag_on_the_inactive_host_grip_changes_order_only_on_drop(cx: &mut TestAppContext) {
    for icons in [true, false] {
        let mut desk = pair(cx, icons);
        desk.group_main();
        let before = order(&mut desk);
        let [active, inactive] = before[..] else {
            panic!("two host views");
        };

        let grip = desk.bounds("drag-host").center();
        let tab = desk.bounds("tab-options").center();
        let host = point(px(90.), tab.y - px(2. * metrics::BUTTON));
        let outside = point(px(600.), tab.y);
        assert!(grip.y > tab.y);

        for destination in [outside, host] {
            desk.grab(grip);
            assert_eq!(order(&mut desk), before);
            desk.drag_to(point(grip.x, grip.y - px(metrics::STEP)), Modifiers::none());
            assert!(desk.cx.update(|_, cx| cx.has_active_drag()));

            desk.drag_to(destination, Modifiers::none());
            assert_eq!(order(&mut desk), before);
            desk.release(destination, Modifiers::none());
            assert!(!desk.cx.update(|_, cx| cx.has_active_drag()));
            if destination == outside {
                assert_eq!(order(&mut desk), before);
            }
        }

        for _ in 0..3 {
            assert_eq!(order(&mut desk), [inactive, active]);
            desk.refresh(REFRESH);
        }
    }
}

fn visible(desk: &mut Workspace) -> Vec<HostViewId> {
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            let mut ids = Vec::new();
            app.for_each_sidebar_host(cx, |_, id, _, _| ids.push(id));
            ids
        })
    })
}

#[gpui::test]
fn filter_text_and_machine_options_have_separate_targets(cx: &mut TestAppContext) {
    let mut desk = pair(cx, true);
    let field = desk.bounds("filter-sidebar");
    let icon = desk.bounds("host-filter");
    assert!(field.left() >= icon.right());
    desk.cx.simulate_click(field.center(), Modifiers::none());
    desk.cx.simulate_keystrokes("b u i l d");
    desk.refresh(REFRESH);
    desk.bounds("sidebar-filter-query");
    assert_eq!(desk.bounds("host-filter"), icon);
    desk.cx.update(|_, cx| {
        desk.driver.desktop.update(cx, |app, cx| {
            assert_eq!(app.machines.sidebar_filter(cx), "build");
        });
    });
    options(&mut desk);
    assert!(desk.cx.debug_bounds("Show idle processes").is_none());
}

fn options(desk: &mut Workspace) {
    let button = desk.bounds("host-filter");
    desk.cx.simulate_click(button.center(), Modifiers::none());
    desk.refresh(REFRESH);

    let first = desk.bounds("All machines");
    assert!(
        first.bottom() < button.top(),
        "menu covers the filter button"
    );
    assert!(first.left() >= px(0.), "menu left the window");
}

fn click_option(desk: &mut Workspace, selector: &'static str) {
    options(desk);
    let row = desk.bounds(selector);
    desk.cx.simulate_click(row.center(), Modifiers::none());
    desk.refresh(REFRESH);
}

#[gpui::test]
fn an_unavailable_host_stays_hidden_in_both_lists_until_all_hosts_is_chosen(
    cx: &mut TestAppContext,
) {
    use super::{Builtin, accessible_labels};

    let directory = tempfile::tempdir().unwrap();
    let offline =
        Host::directory(directory.path().join("Unavailable")).expect("workspace directory");
    let mut desk = with_hosts(
        cx,
        [scene::local_host(), scene::local_host(), offline],
        true,
    );
    let hosts = order(&mut desk);
    let listed = |desk: &mut Workspace| {
        accessible_labels(desk, false)
            .iter()
            .any(|name| name == "Unavailable · Offline")
    };

    desk.cx.simulate_accessibility_activation();
    assert!(listed(&mut desk));
    click_option(&mut desk, "Online machines");
    assert!(!listed(&mut desk));
    assert_eq!(visible(&mut desk), hosts[..2]);

    desk.act(Builtin::ToggleActivitySidebar);
    assert!(desk.cx.debug_bounds("Host unavailable").is_none());
    options(&mut desk);
    desk.cx.simulate_keystrokes("down down space");
    desk.refresh(REFRESH);
    assert_eq!(visible(&mut desk), hosts[1..2]);
    assert!(desk.cx.debug_bounds("Host unavailable").is_none());

    click_option(&mut desk, "All machines");
    desk.bounds("Host unavailable");
    desk.act(Builtin::ToggleActivitySidebar);
    assert!(listed(&mut desk));
    assert_eq!(visible(&mut desk), hosts);
    assert_eq!(order(&mut desk), hosts);
}

#[gpui::test]
fn host_filters_do_not_switch_or_reorder_hosts_and_apply_to_both_lists(cx: &mut TestAppContext) {
    use super::Builtin;

    let mut desk = pair(cx, true);
    let before = order(&mut desk);
    let pane = desk.bounds("pane-header-1");

    options(&mut desk);
    desk.cx.simulate_keystrokes("down down down enter");
    desk.refresh(REFRESH);
    assert_eq!(visible(&mut desk), before[1..]);
    assert_eq!(order(&mut desk), before);
    assert_eq!(desk.bounds("pane-header-1"), pane);

    desk.act(Builtin::ToggleActivitySidebar);
    assert_eq!(visible(&mut desk), before[1..]);

    options(&mut desk);
    desk.cx.simulate_keystrokes("down down space");
    desk.refresh(REFRESH);
    assert_eq!(visible(&mut desk), before);

    desk.act(Builtin::ToggleActivitySidebar);
    assert_eq!(order(&mut desk), before);
    assert_eq!(desk.bounds("pane-header-1"), pane);
}

#[gpui::test]
fn clicking_the_checkbox_changes_membership_without_also_running_the_row_action(
    cx: &mut TestAppContext,
) {
    let mut desk = pair(cx, true);
    let hosts = order(&mut desk);

    options(&mut desk);
    let row = desk.bounds("sidebar-option-3");
    let checkbox = desk.bounds("include-host").center();
    assert!(row.contains(&checkbox), "expected the second host checkbox");
    desk.cx.simulate_click(checkbox, Modifiers::none());
    desk.refresh(REFRESH);
    assert_eq!(visible(&mut desk), hosts[..1]);

    options(&mut desk);
    desk.cx.simulate_click(row.center(), Modifiers::none());
    desk.refresh(REFRESH);
    assert_eq!(visible(&mut desk), hosts[1..]);
    assert_eq!(order(&mut desk), hosts);
}

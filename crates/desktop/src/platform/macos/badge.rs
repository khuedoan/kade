use crate::hosts::HostDeck;
use crate::window::Desktop;
use gpui::{App, Global};
use kade_client::host::ActivityFeed;
use kade_config::{MacIcon, Workspace};
use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use objc2_foundation::NSString;

#[derive(Default)]
struct DockBadge {
    count: usize,
    pending: bool,
}

impl Global for DockBadge {}

pub(crate) fn configure(cx: &mut App, settings: &Workspace) {
    if settings.macos_activity_badge && settings.macos_icon != MacIcon::MenuBar {
        cx.default_global::<DockBadge>();
        refresh(cx);
    } else if cx.has_global::<DockBadge>() {
        let previous = cx.remove_global::<DockBadge>();
        if previous.count != 0 {
            display(0);
        }
    }
}

pub(crate) fn refresh(cx: &mut App) {
    if cx
        .try_global::<DockBadge>()
        .is_some_and(|badge| !badge.pending)
    {
        cx.global_mut::<DockBadge>().pending = true;
        cx.defer(update);
    }
}

fn update(cx: &mut App) {
    if !cx.has_global::<DockBadge>() {
        return;
    }
    let count = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<HostDeck>())
        .filter_map(|window| window.read(cx).ok())
        .flat_map(|deck| deck.machines(cx))
        .map(|view| view.read(cx).badge_count())
        .sum();
    let badge = cx.global_mut::<DockBadge>();
    badge.pending = false;
    if badge.count != count {
        badge.count = count;
        display(count);
    }
}

impl Desktop {
    fn badge_count(&self) -> usize {
        if !self.client_control.owns_host_events()
            || !self.workspace.catalog().connected()
            || self.workspace.host_activity().feed() != ActivityFeed::Live
        {
            return 0;
        }
        self.workspace
            .host_activity()
            .reports()
            .map(|report| &report.row)
            .filter(|row| {
                self.settings
                    .config
                    .workspace
                    .counts_toward_badge(row.activity)
            })
            .filter(|row| !self.workspace.block_muted(row.address.block))
            .filter(|row| self.workspace.catalog().process(&row.pane) == Some(row.address))
            .count()
    }
}

fn display(count: usize) {
    if cfg!(test) {
        return;
    }
    let marker = MainThreadMarker::new().expect("GPUI runs on the main thread");
    let tile = NSApplication::sharedApplication(marker).dockTile();
    let label = (count != 0).then(|| NSString::from_str(&count.to_string()));
    tile.setBadgeLabel(label.as_deref());
}

#[cfg(all(test, feature = "visual-tests"))]
pub(crate) fn shown(cx: &App) -> usize {
    cx.try_global::<DockBadge>().map_or(0, |badge| badge.count)
}

//! Pair the public Lua command set with the visible outcome of each command.

use super::{Contract, Motion, Reason, Region, Response, Route};
use kade_config::commands::{Builtin, Direction};
use kade_protocol::api::window::SplitDirection;

pub(super) fn routes(action: Builtin) -> Vec<Route> {
    use Builtin::*;

    let mut routes = vec![Route::Binding];
    routes.extend(action.keys().iter().copied().map(Route::Shortcut));

    if action != OpenCommandPalette {
        routes.push(Route::Palette);
    }

    if matches!(
        action,
        RenameTab | CloseTab | MoveTabToSession | MuteTab | UnmuteTab | MarkTabRead | MarkTabUnread
    ) {
        routes.push(Route::TabMenu);
    }

    if matches!(
        action,
        RenamePane
            | CopyBlockId
            | MinimizeFloat
            | MinimizeAllFloats
            | RestoreFloat
            | CloseOtherPanes
            | Split(_)
            | ClosePane
            | RequestPaneControl
            | TakePaneControl
            | ReleasePaneControl
            | MovePaneToTab
            | MovePaneToNewTab
            | FloatOrDockPane
            | ZoomOrRestorePane
            | FindTerminalText
            | InsertFile
            | InsertFolder
            | InsertHostPath
            | RecentHostPaths
            | OpenService
            | DownloadFile
            | PreviewFile
            | PreviewVisibleFile
            | QuickPreview
            | RetryTerminalConnection
    ) {
        routes.push(Route::PaneMenu);
    }

    if matches!(action, FindPane | NewTerminal) {
        routes.push(Route::PaneRail);
    }
    if matches!(action, PreviousTab | NextTab) {
        routes.push(Route::Drag);
    }

    if toolbar(action) {
        routes.push(Route::Toolbar);
    }

    if cfg!(target_os = "macos") && menu_bar(action) {
        routes.push(Route::MenuBar);
    }

    routes
}

const fn toolbar(action: Builtin) -> bool {
    use Builtin::*;

    matches!(
        action,
        Split(SplitDirection::Right | SplitDirection::Down)
            | FloatOrDockPane
            | ClosePane
            | ToggleSidebar
            | ToggleFocusMode
            | ToggleActivitySidebar
            | Activity
            | OpenCommandPalette
            | ZoomOrRestorePane
            | FilterSidebar
            | NewTab
            | SwitchTab
            | SwitchSession
            | NewSession
            | ConnectToHost
    )
}

const fn menu_bar(action: Builtin) -> bool {
    use Builtin::*;

    matches!(
        action,
        OpenSettings
            | NewWindow
            | NewTab
            | NewSession
            | GoToDirectory
            | ConnectToHost
            | Split(SplitDirection::Right | SplitDirection::Down | SplitDirection::BestFit)
            | NewFloatingTerminal
            | ClosePane
            | CloseTab
            | UndoClose
            | CopyTerminalSelection
            | PasteIntoTerminal
            | SelectAllScrollback
            | FindTerminalText
            | EnterCopyMode
            | OpenCommandPalette
            | ToggleSidebar
            | ToggleActivitySidebar
            | FilterSidebar
            | TabOverview
            | Activity
            | QuickPreview
            | ToggleFocusMode
            | ZoomOrRestorePane
            | FloatOrDockPane
            | BalanceSplits
            | IncreaseFontSize
            | DecreaseFontSize
            | ResetFontSize
            | PreviousTab
            | NextTab
            | PreviousPane
            | NextPane
            | FindPane
            | SwitchSession
            | GettingStarted
            | CheckForUpdates
    )
}

pub(super) fn contract(command: Builtin, route: Route) -> Contract {
    match (command, route) {
        (Builtin::ToggleFocusMode, Route::Toolbar) => {
            return super::local(
                "Focus Mode active over two panes and a docked sidebar",
                Region::Grid.shows("split layout and sidebar restored"),
            )
            .moving(Motion::Layout);
        }
        (Builtin::SwitchTab, Route::Toolbar) => {
            return picker("compact tab selector", "tab picker visible");
        }
        (Builtin::FindPane, Route::PaneRail) => {
            return picker("more panes than rail slots", "pane picker visible");
        }
        (Builtin::NewTerminal, Route::PaneRail) => {
            return super::request(
                "compact pane rail with Add",
                Region::Grid.shows("one new pane is focused"),
                Region::Terminal.shows("shell in the new pane"),
            )
            .moving(Motion::Layout)
            .keeping(&[Region::Window, Region::WindowControls]);
        }
        (Builtin::NextTab, Route::Drag) => {
            return step("swipe left on the compact selector", "next tab active");
        }
        (Builtin::PreviousTab, Route::Drag) => {
            return step("swipe right on the compact selector", "previous tab active");
        }
        _ => {}
    }

    let mut contract = outcome(command);

    if matches!(route, Route::Palette | Route::PaneMenu | Route::TabMenu)
        && let Response::NoLocalPaint { reply, .. } = contract.response
    {
        let first = Region::Palette.shows("picker dismissed");
        contract.response = reply.map_or(Response::Local { first }, |reply| Response::Request {
            first,
            reply,
        });
    }

    contract
}

const fn picker(setup: &'static str, effect: &'static str) -> Contract {
    super::local(setup, Region::Palette.shows(effect)).keeping(&[Region::Window, Region::Grid])
}

const fn split(effect: &'static str) -> Contract {
    super::request(
        "focused editor with room to split",
        Region::Grid.shows(effect),
        Region::Terminal.shows("shell at the new grid size"),
    )
    .moving(Motion::Layout)
    .keeping(&[Region::Window, Region::SidebarTools])
}

const fn scroll(effect: &'static str) -> Contract {
    super::local(
        "scrollback between two marked prompts",
        Region::Terminal.shows(effect),
    )
    .moving(Motion::Scroll)
    .keeping(&[Region::Header, Region::Grid])
}

const fn step(setup: &'static str, effect: &'static str) -> Contract {
    super::local(setup, Region::Tabs.shows(effect))
        .moving(Motion::Layout)
        .keeping(&[Region::SidebarTools])
}

const fn focus(effect: &'static str) -> Contract {
    super::local("center pane in a grid", Region::Cursor.shows(effect))
        .moving(Motion::Layout)
        .keeping(&[Region::Grid, Region::SidebarTools])
}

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

#[expect(
    clippy::too_many_lines,
    reason = "An exhaustive match ties every Builtin to a visual contract"
)]
const fn outcome(command: Builtin) -> Contract {
    use Builtin::*;
    use Region::{
        Control, Cursor, Find, Float, Grid, Header, Native, Notice, Palette, Preview, Selection,
        Session, Sidebar, SidebarTools, Tabs, Terminal, Window, WindowControls,
    };

    match command {
        OpenCommandPalette => picker("terminal focused", "command search focused"),
        GettingStarted => picker("new workspace", "setup instructions visible"),
        OpenDiagnostics => super::local(
            "workspace window",
            Native.shows("diagnostics window shows connection, sync, and graphics"),
        ),
        QuickTerminal => super::local(
            "quick terminal hidden",
            Window.shows("quick terminal visible"),
        )
        .moving(Motion::Animation)
        .keeping(&[Native]),

        ConnectToHost => picker("local tab", "ticket field focused"),
        RemoteHosts => picker("saved hosts", "host list visible"),
        ForgetSavedHost => picker("saved hosts", "forget host picker visible"),
        UseCurrentHostAsHome => super::request(
            "connected host",
            Notice.shows("saving home"),
            Notice.shows("home saved"),
        ),
        ShareCurrentHost => super::request(
            "home and connected host",
            Notice.shows("sharing host"),
            Notice.shows("host shared"),
        ),
        ForwardTcpPortOrSocket => picker("connected Iroh host", "forwarding choices visible"),
        NextHost => step("two connected hosts", "next host active"),
        PreviousHost => step("two connected hosts", "previous host active"),
        DisconnectHost => step("connected host and local tab", "local tab active"),

        NewTerminal => split("pane added on preferred axis"),
        Split(SplitDirection::BestFit) => split("larger usable dimension split"),
        Split(SplitDirection::Left) => split("pane added on left"),
        Split(SplitDirection::Right) => split("pane added on right"),
        Split(SplitDirection::Up) => split("pane added above"),
        Split(SplitDirection::Down) => split("pane added below"),
        RenamePane => picker("named pane", "pane name editable"),
        MinimizeFloat | MinimizeAllFloats => super::local(
            "two floating panes",
            Float.shows("selected floats minimized"),
        )
        .moving(Motion::Layout),
        RestoreFloat => super::local(
            "minimized pane",
            Float.shows("last minimized pane restored"),
        )
        .moving(Motion::Layout),
        FloatOrDockPane => super::local("two tiled panes", Float.shows("active pane floating"))
            .moving(Motion::Layout),
        NewFloatingTerminal => super::request(
            "tiled pane",
            Float.shows("new float in place"),
            Terminal.shows("shell in float"),
        )
        .moving(Motion::Layout),
        CloseOtherPanes => {
            super::local("three idle splits", Grid.shows("only active pane remains"))
                .moving(Motion::Layout)
        }
        CloseOtherTabs | CloseLeftTabs | CloseRightTabs => step(
            "active middle tab in one session",
            "requested siblings removed",
        ),
        MuteTab => step("unmuted tab", "mute indicator appears"),
        UnmuteTab => step("muted tab", "mute indicator clears"),
        MarkTabUnread => step("read tab", "unread indicator appears"),
        MarkTabRead => step("unread tab", "unread indicator clears"),

        ActivitySession => picker("two sessions reporting activity", "grouped activity list"),
        ActivityPriority => picker("two priorities in one session", "highest priority first"),
        Activity => picker("reporting shell", "activity picker visible"),
        GoToDirectory | InsertHostPath | CopyHostDirectory => super::request(
            "live shell",
            Palette.shows("directory picker visible"),
            Palette.shows("directory rows ready"),
        ),
        RecentHostPaths => picker("path history", "recent paths visible"),
        ToggleSidebar => {
            super::local("sidebar docked", Sidebar.shows("sidebar hidden")).moving(Motion::Layout)
        }
        ToggleActivitySidebar => {
            super::local("tabs sidebar", Sidebar.shows("activity rows replace tabs"))
                .keeping(&[SidebarTools])
        }
        FilterSidebar => {
            super::local("tabs sidebar", Sidebar.shows("filter focused")).keeping(&[SidebarTools])
        }
        ToggleFocusMode => super::local(
            "two panes and sidebar",
            Grid.shows("focused view fills window"),
        )
        .moving(Motion::Layout),
        FindPane => picker("two panes", "pane picker visible"),
        FindTerminalText => super::local("searchable editor", Find.shows("search field focused"))
            .moving(Motion::Layout)
            .keeping(&[Grid]),
        IncreaseFontSize | DecreaseFontSize | ResetFontSize => super::local(
            "font one step above default",
            Terminal.shows("glyphs at requested size"),
        )
        .moving(Motion::Layout)
        .keeping(&[Header, Grid]),

        CopyBlockId => super::quiet("live pane", Reason::ClipboardWrite, None),
        EnterCopyMode => super::local("terminal focused", Cursor.shows("copy cursor active")),
        InsertFolder | InsertFile => super::local(
            "shell accepts uploads",
            Native.shows("file chooser visible"),
        ),
        OpenService => super::request(
            "host with a service",
            Palette.shows("service picker visible"),
            Palette.shows("ports listed"),
        ),
        DownloadFile => picker("connected Iroh host", "download path editable"),
        QuickPreview => super::request(
            "file link under pointer",
            Preview.shows("selected file"),
            Preview.shows("file content ready"),
        ),
        PreviewFile => picker("live shell", "preview path editable"),
        PreviewVisibleFile => picker("several paths in view", "visible paths listed"),

        ScrollLineUp => scroll("one line earlier"),
        ScrollLineDown => scroll("one line later"),
        ScrollHalfPageUp => scroll("half page earlier"),
        ScrollHalfPageDown => scroll("half page later"),
        ScrollToTop => scroll("oldest row visible"),
        ScrollToBottom => scroll("live bottom row visible"),
        PreviousPrompt => scroll("previous prompt visible"),
        NextPrompt => scroll("next prompt visible"),
        SelectAllScrollback => {
            super::local("loaded scrollback", Selection.shows("buffer selected"))
        }
        CopyTerminalSelection => super::quiet("selected text", Reason::ClipboardWrite, None),
        PasteIntoTerminal => super::quiet(
            "short single-line clipboard",
            Reason::ProgramControlsEcho,
            Some(Terminal.shows("pasted text echoed")),
        ),
        RetryTerminalConnection => super::request(
            "disconnected pane",
            Header.shows("retry acknowledged"),
            Terminal.shows("live snapshot restored"),
        ),

        SwitchTab => picker("three tabs", "tab picker visible"),
        TabOverview => super::local(
            "sixteen tabs",
            Region::Overview.shows("visible preview cards"),
        )
        .moving(Motion::Layout),
        PickWorktree => picker("repository with worktrees", "worktree picker visible"),
        ProjectAgents => picker("session with agents", "agent picker visible"),
        SwitchSession => picker("three sessions", "session picker visible"),
        NextSession => step("three sessions", "next session visible"),
        PreviousSession => step("three sessions", "previous session visible"),
        MoveTabNextSession | MoveTabPreviousSession => {
            step("tab in middle session", "tab moved to adjacent session")
        }
        NewSession => picker("host catalog ready", "new session name editable"),
        RenameSession => picker("named sessions", "rename choices visible"),
        RemoveEmptySession => picker("one empty session", "removal choices visible"),
        CloseSession => super::request(
            "remote session in scope",
            Session.shows("close pending"),
            Session.shows("session closed"),
        ),
        MoveSessionEarlier | MoveSessionLater => super::local(
            "middle session selected",
            Session.shows("session order updated"),
        )
        .moving(Motion::Layout),
        MoveTabToSession => picker("assignable tab", "destination sessions visible"),

        OpenTabWindow => {
            super::local("hosted tab", Native.shows("new tab window")).keeping(&[WindowControls])
        }
        NewTab => super::request(
            "active tab",
            Tabs.shows("new tab selected"),
            Terminal.shows("shell ready"),
        )
        .moving(Motion::Layout),
        RenameTab => picker("named tab", "tab name editable"),
        CloseTab => step("idle tab with sibling", "sibling selected"),
        ClosePane => super::local("two idle splits", Grid.shows("remaining pane fills space"))
            .moving(Motion::Layout),
        RequestPaneControl | TakePaneControl => super::request(
            "watching remote pane",
            Control.shows("claim pending"),
            Control.shows("control granted"),
        ),
        ReleasePaneControl => super::request(
            "controlling shared pane",
            Control.shows("release pending"),
            Control.shows("watching pane"),
        ),
        UndoClose => step("recently closed tab", "closed layout restored"),
        RemoveEmptyTab => step("empty tab with sibling", "empty tab removed"),
        MovePaneToTab => picker("two tabs and two panes", "destination tabs visible"),
        MovePaneToNewTab => step("two panes", "new tab contains focused pane"),
        PreviousTab => step("middle tab", "previous tab active"),
        NextTab => step("middle tab", "next tab active"),
        NavigateBack => focus("prior focus restored"),
        NavigateForward => focus("forward focus restored"),
        MoveTabEarlier | MoveTabLater => step("middle tab", "tab reordered"),
        ZoomOrRestorePane => super::local("tiled panes", Grid.shows("active pane zoomed"))
            .moving(Motion::Layout)
            .keeping(&[SidebarTools]),
        Move(_) => super::local(
            "adjacent tiled panes",
            Grid.shows("panes exchange positions"),
        )
        .moving(Motion::Layout),
        MovePanePreviousTab | MovePaneNextTab => step("two tabs", "focused pane changes tabs"),
        LastTab => step("two visited tabs", "previously visited tab active"),
        FullScreen => super::local("visible window", Grid.shows("grid fills requested area"))
            .moving(Motion::Animation)
            .keeping(&[]),
        NewWindow => super::local("workspace window", Native.shows("another workspace window"))
            .keeping(&[Tabs]),
        Quit => super::local("isolated app", Window.shows("window no longer visible"))
            .keeping(&[Native]),
        OpenSettings => super::local("settings window", Native.shows("settings opens")),
        CheckForUpdates => super::local(
            "managed or external installation",
            Native.shows("update window opens"),
        ),
        OpenConfig => super::local("configured editor", Native.shows("configuration opens")),
        ReloadConfig => super::local("valid settings", Notice.shows("configuration reloaded")),
        NextPane => focus("next pane active"),
        PreviousPane => focus("previous pane active"),
        Focus(Direction::Left) => focus("left neighbor active"),
        Focus(Direction::Right) => focus("right neighbor active"),
        Focus(Direction::Up) => focus("upper neighbor active"),
        Focus(Direction::Down) => focus("lower neighbor active"),
        Resize(_) | BalanceSplits => super::local(
            "unequal splits",
            Grid.shows("divider at requested position"),
        )
        .moving(Motion::Layout)
        .keeping(&[SidebarTools]),
        PreferSideBySideSplits | PreferStackedSplits => {
            super::quiet("active layout", Reason::FutureSplitPreference, None)
        }
    }
}

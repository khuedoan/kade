//! Input paths handled outside the named command table.

use super::{Contract, Motion, Reason, Region, Route};

macro_rules! gestures {
    ($($(#[$platform:meta])? $action:ident = $name:literal => [$($route:ident),+],)+) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub(crate) enum Gesture { $($(#[$platform])? $action,)+ }

        impl Gesture {
            pub(crate) const ALL: &[Self] = &[$($(#[$platform])? Self::$action,)+];

            pub(super) const fn id(self) -> &'static str {
                match self { $($(#[$platform])? Self::$action => concat!("direct.", stringify!($action)),)+ }
            }

            pub(super) const fn name(self) -> &'static str {
                match self { $($(#[$platform])? Self::$action => $name,)+ }
            }

            const fn paths(self) -> &'static [Route] {
                match self { $($(#[$platform])? Self::$action => &[$(Route::$route),+],)+ }
            }
        }
    };
}

gestures! {
    Type = "Type at a shell prompt" => [Keyboard],
    Repeat = "Hold a character key" => [Keyboard],
    Release = "Release a key after a focus change" => [Keyboard],
    PrivateInput = "Type in a private prompt" => [Keyboard, Composition],
    Compose = "Edit marked text" => [Composition],
    Commit = "Commit marked text" => [Composition],
    CancelComposition = "Cancel marked text" => [Composition],
    JumpTab = "Select tabs 1 through 9" => [Keyboard],
    Chord = "Start a shortcut sequence" => [Keyboard],
    CancelChord = "Cancel a shortcut sequence" => [Keyboard],
    ShortcutMode = "Enter a shortcut mode" => [Keyboard],
    CustomScroll = "Run a configured scroll distance" => [Binding],
    MultilinePaste = "Paste multiple lines" => [Keyboard],
    ConfirmPaste = "Confirm a pending paste" => [Keyboard, Pointer],
    CancelPaste = "Cancel a pending paste" => [Keyboard, Pointer],
    DropFiles = "Drop files on a terminal" => [Drag],

    PressPane = "Focus a pane" => [Pointer, Accessibility],
    SelectText = "Drag over terminal text" => [Drag],
    SelectWord = "Double-click a word" => [Pointer],
    OpenLink = "Open a terminal link" => [Pointer],
    ReportMouse = "Send a mouse event to a terminal program" => [Pointer],
    Scroll = "Scroll terminal history" => [Pointer, Touch],
    CancelScroll = "Cancel a trackpad scroll" => [Touch],
    ProgramScroll = "Scroll inside a terminal program" => [Pointer, Touch],
    Scrollbar = "Drag the terminal scrollbar" => [Drag],
    CopyMotion = "Navigate in copy mode" => [Keyboard],
    CopySelection = "Extend a copy mode selection" => [Keyboard],
    CopyFind = "Search from copy mode" => [Keyboard],
    CopyExit = "Leave copy mode" => [Keyboard],

    RevealHeader = "Reveal pane controls on hover" => [Pointer],
    PaneMenu = "Open pane actions" => [Pointer, Accessibility],
    ToggleZoom = "Double-click a floating pane header" => [Pointer],
    SplitDrag = "Resize a split with an editor running" => [Drag, Accessibility],
    SplitSnap = "Snap the divider to the center" => [Drag],
    SplitPrecise = "Hold Alt while dragging through the snap zone" => [Drag],
    SplitClamp = "Drag against a pane's minimum width or height" => [Drag],
    SplitBalance = "Double-click a divider to balance two panes" => [Pointer],
    FloatMove = "Move a floating pane" => [Drag],
    FloatResize = "Resize a floating pane" => [Drag],
    Dock = "Dock a floating pane" => [Pointer, Keyboard],
    PaneDrop = "Drag a pane to a split edge" => [Drag],
    TabDrop = "Drop a pane on a different tab" => [Drag],
    CancelDrag = "Cancel a pane drag" => [Keyboard],
    SidebarResize = "Resize the sidebar" => [Drag, Accessibility],
    SidebarReset = "Double-click the sidebar divider to restore its width" => [Pointer],
    SwipeSidebar = "Swipe horizontally across the sidebar threshold" => [Touch],
    CancelSidebarSwipe = "Cancel a partial sidebar swipe" => [Touch],
    RevealSidebar = "Reveal Focus Mode controls" => [Pointer],
    FocusList = "Select a pane in Focus Mode" => [Pointer, Keyboard],
    RailSelect = "Focus a visible pane in the compact rail" => [Pointer, Accessibility],
    CompactTabMenu = "Right-click the compact tab selector" => [Pointer],
    CancelTabSwipe = "Release a diagonal drag on the tab selector" => [Drag],
    TabSelect = "Open a sidebar tab" => [Pointer, Accessibility],
    TabMenu = "Right-click a different tab" => [Pointer],
    TabOptions = "Open actions for the selected tab" => [Pointer, Accessibility],
    TabReorder = "Reorder sidebar tabs" => [Drag],
    HostReorder = "Drag a host grip onto another host" => [Drag],
    SessionMenu = "Right-click a session heading" => [Pointer],
    SessionAdd = "Add a tab to a session from its heading" => [Pointer, Accessibility],
    SessionDrop = "Assign a dragged tab to a session" => [Drag],
    HostToggle = "Collapse or expand a host" => [Pointer, Accessibility],
    SessionToggle = "Collapse or expand a session" => [Pointer, Accessibility],
    SidebarScroll = "Scroll the tab list" => [Pointer, Touch],
    SidebarSearch = "Filter a collapsed session" => [Keyboard],
    SidebarClear = "Clear the tab filter" => [Keyboard, Pointer],
    HostOptions = "Open the sidebar filter menu" => [Pointer, Accessibility],
    HostOnly = "Isolate a host with its name or Enter" => [Pointer, Keyboard, Accessibility],
    HostMembership = "Toggle a host with its checkbox or Space" => [Pointer, Keyboard, Accessibility],
    HostsAll = "Clear host filters" => [Pointer, Keyboard, Accessibility],
    HostsOnline = "Show online hosts" => [Pointer, Keyboard, Accessibility],
    ActivityIdle = "Toggle idle processes" => [Pointer, Keyboard, Accessibility],
    ActivitySession = "Group activity by session" => [Pointer, Keyboard, Accessibility],
    ActivityPriority = "Group activity by priority" => [Pointer, Keyboard, Accessibility],
    Tooltip = "Inspect the current tab title" => [Pointer],
    ActivitySelect = "Open the reporting pane" => [Pointer, Keyboard],

    EditQuery = "Edit picker text" => [Keyboard, Composition],
    PickerMove = "Move through picker results" => [Keyboard, Pointer],
    PickerAccept = "Activate a picker result" => [Keyboard, Pointer],
    PickerCancel = "Dismiss a picker" => [Keyboard, Pointer],
    ActionPrompt = "Choose an action argument" => [Keyboard, Pointer],
    PanelNavigate = "Navigate a custom panel" => [Keyboard],
    PanelActivate = "Activate a panel action" => [Keyboard, Pointer],
    FindQuery = "Edit the pane search query" => [Keyboard],
    FindNext = "Visit the next match" => [Keyboard, Pointer],
    FindPrevious = "Visit the previous match" => [Keyboard, Pointer],
    FindClose = "Dismiss pane search" => [Keyboard, Pointer],
    NarrowFind = "Resize through the Find threshold" => [Drag, Window],

    OverviewMove = "Move the overview selection" => [Keyboard],
    OverviewMark = "Mark a preview" => [Keyboard, Pointer],
    OverviewSelect = "Open a previewed tab" => [Keyboard, Pointer],
    OverviewReorder = "Move a marked tab group" => [Drag, Keyboard, Pointer],
    OverviewScroll = "Scroll the preview grid" => [Pointer, Touch],
    OverviewMute = "Mute or unmute marked tabs" => [Keyboard],
    OverviewRead = "Update read state on marked tabs" => [Keyboard],
    OverviewSession = "Choose a session for marked tabs" => [Keyboard, Pointer],
    OverviewClose = "Close marked tabs" => [Keyboard, Pointer],
    OverviewDismiss = "Leave the overview" => [Keyboard, Pointer],

    PreviewFile = "Switch to an adjacent file" => [Keyboard, Pointer],
    PreviewPage = "Turn a PDF page" => [Keyboard, Pointer],
    PreviewEdge = "Jump to the first or last PDF page" => [Keyboard],
    PreviewScroll = "Scroll a text preview" => [Keyboard, Pointer, Touch],
    PreviewSave = "Save a preview copy" => [Keyboard, Pointer],
    PreviewOpen = "Open a preview in the system viewer" => [Keyboard, Pointer],
    PreviewClose = "Dismiss a file preview" => [Keyboard, Pointer],
    FilePaneOpen = "Open the preview in a pane" => [Pointer, Accessibility],
    FilePaneScroll = "Scroll a text file pane" => [Keyboard, Pointer, Touch],
    FilePaneMove = "Move a file to another terminal in the tab" => [Drag],
    FilePaneClose = "Close a file from its pane header" => [Pointer, Accessibility],

    WindowResize = "Resize the application window" => [Window],
    WindowDrag = "Move the application window" => [Drag],
    WindowMaximize = "Maximize or restore the window" => [Pointer, Window],
    WindowMinimize = "Minimize the application window" => [Window],
    WindowFocus = "Leave and return to a window" => [Window],
    WindowClose = "Close the application window" => [Window],
    #[cfg(target_os = "macos")]
    Hide = "Hide Kade" => [MenuBar],
    #[cfg(target_os = "macos")]
    HideOthers = "Hide other apps" => [MenuBar],
    #[cfg(target_os = "macos")]
    ShowAll = "Show all apps" => [MenuBar],
    #[cfg(target_os = "macos")]
    FullScreen = "Enter or leave full screen" => [MenuBar],
    #[cfg(target_os = "macos")]
    Quit = "Quit Kade" => [MenuBar],
    DisplayChange = "Move to another display scale" => [Window],
    Wake = "Resume after display sleep" => [Window],
    Reconnect = "Resume an interrupted connection" => [Window, Keyboard],
}

const fn edit_picker(effect: &'static str) -> Contract {
    super::local(
        "open picker with matching rows",
        Region::Palette.shows(effect),
    )
    .keeping(&[Region::Grid])
}

const fn filter_sidebar(setup: &'static str, region: Region, effect: &'static str) -> Contract {
    super::local(setup, region.shows(effect))
        .moving(Motion::Layout)
        .keeping(&[Region::Grid, Region::WindowControls])
}

const fn overview(effect: &'static str) -> Contract {
    super::local("sixteen tabs in overview", Region::Overview.shows(effect))
}

const fn resize(setup: &'static str, effect: &'static str, motion: Motion) -> Contract {
    super::request(
        setup,
        Region::Divider.shows(effect),
        Region::Terminal.shows("editor reflows without typing"),
    )
    .moving(motion)
    .keeping(&[Region::SidebarTools])
}

const fn drag(setup: &'static str, region: Region, effect: &'static str) -> Contract {
    super::local(setup, region.shows(effect))
        .moving(Motion::Drag)
        .keeping(&[Region::SidebarTools])
}

const fn file(effect: &'static str) -> Contract {
    super::local("open file preview", Region::Preview.shows(effect)).keeping(&[Region::Grid])
}

impl Gesture {
    pub(super) fn routes(self) -> impl Iterator<Item = Route> {
        let mut paths = self.paths().to_vec();
        if self == Self::JumpTab {
            let alt = [
                "Alt 1", "Alt 2", "Alt 3", "Alt 4", "Alt 5", "Alt 6", "Alt 7", "Alt 8", "Alt 9",
            ];
            paths.extend(alt.map(Route::Shortcut));
            #[cfg(target_os = "macos")]
            {
                let cmd = [
                    "Cmd 1", "Cmd 2", "Cmd 3", "Cmd 4", "Cmd 5", "Cmd 6", "Cmd 7", "Cmd 8", "Cmd 9",
                ];
                paths.extend(cmd.map(Route::Shortcut));
            }
        }

        #[cfg(target_os = "macos")]
        match self {
            Self::WindowMinimize => paths.extend([Route::MenuBar, Route::Shortcut("Cmd M")]),
            Self::WindowClose => paths.extend([Route::MenuBar, Route::Shortcut("Cmd Shift W")]),
            Self::WindowMaximize => paths.push(Route::MenuBar),
            Self::HideOthers => paths.push(Route::Shortcut("Cmd Alt H")),
            Self::FullScreen => paths.push(Route::Shortcut("Cmd Ctrl F")),
            Self::Quit => paths.push(Route::Shortcut("Cmd Q")),
            Self::FindNext => paths.push(Route::Shortcut("Cmd G")),
            Self::FindPrevious => paths.push(Route::Shortcut("Cmd Shift G")),
            _ => {}
        }

        paths.into_iter()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "Each direct input needs an explicit visual contract"
    )]
    pub(super) const fn contract(self) -> Contract {
        use Region::{
            Activity, Control, Cursor, Find, Float, Grid, Header, Native, Notice, Palette, Preview,
            Selection, Sidebar, SidebarTools, Tabs, Terminal, Window, WindowControls,
        };

        match self {
            Self::Type | Self::Repeat => super::quiet(
                "shell with echo",
                Reason::ProgramControlsEcho,
                Some(Terminal.shows("characters echoed in order")),
            ),
            Self::Release => super::quiet("held key in original pane", Reason::KeyRelease, None),
            Self::PrivateInput => super::quiet("echo disabled", Reason::PrivateInput, None),
            Self::Compose => super::local("composition active", Cursor.shows("preedit updated")),
            Self::Commit | Self::CancelComposition => {
                super::local("marked text", Cursor.shows("preedit removed"))
            }
            Self::JumpTab => {
                super::local("nine tabs", Tabs.shows("numbered tab active")).moving(Motion::Layout)
            }
            Self::Chord | Self::ShortcutMode => super::local(
                "configured sequence",
                Notice.shows("continuation hints visible"),
            ),
            Self::CancelChord => {
                super::local("unfinished shortcut", Notice.shows("hints dismissed"))
            }
            Self::MultilinePaste | Self::DropFiles => super::local(
                "remote terminal with insert confirmation",
                Notice.shows("insert confirmation visible"),
            ),
            Self::ConfirmPaste => super::request(
                "insert prompt",
                Notice.shows("prompt dismissed"),
                Terminal.shows("text inserted"),
            ),
            Self::CancelPaste => {
                super::local("pending paste", Notice.shows("pending paste cleared"))
            }

            Self::PressPane => {
                super::local("unfocused neighbor", Cursor.shows("clicked pane focused"))
                    .keeping(&[Grid])
            }
            Self::SelectText => super::local(
                "several text rows",
                Selection.shows("selection follows pointer"),
            )
            .moving(Motion::Drag)
            .keeping(&[Grid]),
            Self::SelectWord => {
                super::local("cursor on a word", Selection.shows("whole word selected"))
            }
            Self::OpenLink => super::local("link under pointer", Native.shows("link target opens")),
            Self::ReportMouse | Self::ProgramScroll => super::quiet(
                "program owns mouse events",
                Reason::ProgramControlsEcho,
                Some(Terminal.shows("program handles mouse input")),
            ),
            Self::Scroll | Self::CustomScroll => {
                super::local("long scrollback", Terminal.shows("viewport follows delta"))
                    .moving(Motion::Scroll)
                    .keeping(&[Grid, Header])
            }
            Self::CancelScroll => super::quiet(
                "trackpad gesture in progress",
                Reason::CancelledScroll,
                None,
            ),
            Self::Scrollbar => super::local(
                "scrollback thumb visible",
                Terminal.shows("viewport follows thumb"),
            )
            .moving(Motion::Drag)
            .keeping(&[Grid]),
            Self::CopyMotion => super::local(
                "copy cursor active",
                Cursor.shows("cursor at motion target"),
            )
            .moving(Motion::Layout),
            Self::CopySelection => super::local(
                "copy selection anchored",
                Selection.shows("selection extended"),
            )
            .moving(Motion::Layout),
            Self::CopyFind => super::local("copy cursor active", Find.shows("Find focused")),
            Self::CopyExit => super::local("copy mode", Cursor.shows("terminal cursor restored")),

            Self::RevealHeader => {
                super::local("header on hover", Header.shows("controls visible")).keeping(&[Grid])
            }
            Self::PaneMenu => {
                super::local("pane title visible", Palette.shows("pane actions visible"))
                    .keeping(&[Grid])
            }
            Self::ToggleZoom => {
                super::local("floating pane above grid", Grid.shows("pane zoom toggled"))
                    .moving(Motion::Layout)
            }
            Self::SplitDrag => resize(
                "split editor with visible divider",
                "divider follows requested offset",
                Motion::Drag,
            ),
            Self::SplitSnap => resize(
                "off-center divider between two editors",
                "divider reaches the midpoint inside the snap zone",
                Motion::Drag,
            )
            .keeping(&[SidebarTools, Grid]),
            Self::SplitPrecise => resize(
                "two editors and Alt held inside the snap zone",
                "divider stays under the pointer",
                Motion::Drag,
            ),
            Self::SplitClamp => resize(
                "two panes above their minimum sizes",
                "divider stops at the minimum width or height",
                Motion::Drag,
            ),
            Self::SplitBalance => resize(
                "two unequal editor panes",
                "divider returns to the midpoint",
                Motion::Layout,
            )
            .keeping(&[SidebarTools, Grid]),
            Self::FloatMove => drag("floating pane", Float, "float follows pointer"),
            Self::FloatResize => drag("floating pane", Float, "opposite edge stays put"),
            Self::Dock => {
                super::local("floating pane", Grid.shows("float tiled")).moving(Motion::Layout)
            }
            Self::PaneDrop => drag("two tiled panes", Grid, "drop preview snaps to edge"),
            Self::TabDrop => drag(
                "two tabs and a dragged pane",
                Tabs,
                "target tab receives pane",
            ),
            Self::CancelDrag => super::local(
                "pane drag in progress",
                Grid.shows("original layout restored"),
            )
            .moving(Motion::Layout),
            Self::SidebarResize => {
                super::local("docked sidebar", Sidebar.shows("width follows divider"))
                    .moving(Motion::Drag)
                    .keeping(&[WindowControls])
            }
            Self::SidebarReset => super::local(
                "sidebar wider than its configured width",
                Sidebar.shows("configured width restored"),
            )
            .moving(Motion::Layout)
            .keeping(&[WindowControls]),
            Self::SwipeSidebar => super::local(
                "docked sidebar",
                Sidebar.shows("sidebar visibility toggled"),
            )
            .moving(Motion::Layout),
            Self::CancelSidebarSwipe => super::quiet(
                "horizontal swipe below the toggle threshold",
                Reason::CancelledScroll,
                None,
            )
            .keeping(&[Sidebar, Grid]),
            Self::RevealSidebar => {
                super::local("Focus Mode", SidebarTools.shows("edge controls visible"))
                    .keeping(&[Grid])
            }
            Self::FocusList => super::local(
                "Focus Mode pane list",
                Cursor.shows("selected pane focused"),
            )
            .moving(Motion::Layout),
            Self::RailSelect => super::local(
                "inactive compact pane button",
                Grid.shows("selected pane replaces the previous pane"),
            )
            .keeping(&[WindowControls]),
            Self::CompactTabMenu => super::local(
                "compact selector with a second tab",
                Palette.shows("active tab actions at the pointer"),
            )
            .keeping(&[Grid, Tabs]),
            Self::CancelTabSwipe => super::quiet(
                "compact selector with a second tab",
                Reason::OffAxisDrag,
                None,
            )
            .keeping(&[Tabs, Grid]),
            Self::TabSelect => {
                super::local("inactive sidebar tab", Tabs.shows("clicked tab active"))
                    .moving(Motion::Layout)
            }
            Self::TabMenu => super::local(
                "inactive sidebar tab",
                Palette.shows("target tab actions visible"),
            )
            .keeping(&[Grid]),
            Self::TabOptions => super::local(
                "selected sidebar tab",
                Palette.shows("selected tab actions visible"),
            )
            .keeping(&[Grid]),
            Self::TabReorder => drag("two sidebar tabs", Tabs, "tab order follows drop target"),
            Self::HostReorder => drag(
                "inactive host below the active host",
                Sidebar,
                "host drag preview follows the grip without switching hosts",
            )
            .keeping(&[SidebarTools, Grid]),
            Self::SessionMenu => super::local(
                "named session with an open tab",
                Palette.shows("session actions at the pointer"),
            )
            .keeping(&[Grid]),
            Self::SessionAdd => super::request(
                "named session with room for another tab",
                Tabs.shows("new tab selected in that session"),
                Terminal.shows("shell ready"),
            )
            .moving(Motion::Layout)
            .keeping(&[SidebarTools]),
            Self::SessionDrop => drag("two named sessions", Tabs, "tab under target session"),
            Self::HostToggle | Self::SessionToggle => {
                super::local("expanded sidebar group", Sidebar.shows("group rows hidden"))
                    .moving(Motion::Layout)
                    .keeping(&[SidebarTools])
            }
            Self::SidebarScroll => super::local("long tab list", Tabs.shows("new rows visible"))
                .moving(Motion::Scroll)
                .keeping(&[SidebarTools]),
            Self::SidebarSearch => super::local(
                "collapsed matching session",
                Tabs.shows("matching tab revealed"),
            )
            .moving(Motion::Layout)
            .keeping(&[SidebarTools]),
            Self::SidebarClear => super::local(
                "active sidebar filter",
                Tabs.shows("saved collapse state restored"),
            )
            .moving(Motion::Layout)
            .keeping(&[SidebarTools]),
            Self::HostOptions => super::local(
                "docked sidebar showing tabs or activity",
                Palette.shows("host filters visible above the footer"),
            )
            .keeping(&[Grid, SidebarTools]),
            Self::HostOnly => {
                filter_sidebar("two visible hosts", Sidebar, "only the chosen host remains")
            }
            Self::HostMembership => filter_sidebar(
                "three visible hosts",
                Sidebar,
                "only the checked host is removed",
            ),
            Self::HostsAll => filter_sidebar(
                "one host isolated and offline hosts hidden",
                Sidebar,
                "all hosts return in saved order",
            ),
            Self::HostsOnline => {
                filter_sidebar("one host disconnected", Sidebar, "offline hosts hidden")
            }
            Self::ActivityIdle => filter_sidebar(
                "one idle program and one blocked program",
                Activity,
                "idle row hidden and blocked row retained",
            ),
            Self::ActivitySession => filter_sidebar(
                "activity grouped by priority",
                Activity,
                "reports under session headings",
            ),
            Self::ActivityPriority => filter_sidebar(
                "activity grouped by session",
                Activity,
                "reports under priority headings",
            ),
            Self::Tooltip => super::local(
                "hover delay elapsed",
                Notice.shows("current tab label visible"),
            )
            .keeping(&[Grid]),
            Self::ActivitySelect => super::local(
                "reporting pane in another tab",
                Activity.shows("reporting pane selected"),
            )
            .moving(Motion::Layout),

            Self::EditQuery => edit_picker("query and candidates updated"),
            Self::PickerMove => edit_picker("next candidate highlighted").moving(Motion::Scroll),
            Self::PickerAccept | Self::PickerCancel => edit_picker("picker dismissed"),
            Self::ActionPrompt => edit_picker("chosen argument marked"),
            Self::PanelNavigate => {
                super::local("focused custom panel", Control.shows("selected item moves"))
                    .moving(Motion::Scroll)
            }
            Self::PanelActivate => {
                super::local("custom panel button", Control.shows("button activated"))
            }
            Self::FindQuery => {
                super::local("Find focused", Find.shows("query appears")).keeping(&[Grid])
            }
            Self::FindPrevious | Self::FindNext => super::local(
                "Find with multiple hits",
                Selection.shows("requested match visible"),
            )
            .moving(Motion::Scroll)
            .keeping(&[Grid]),
            Self::FindClose => {
                super::local("Find open", Find.shows("search dismissed")).keeping(&[Grid])
            }
            Self::NarrowFind => super::local(
                "Find open at the width threshold",
                Find.shows("search controls remain usable"),
            )
            .moving(Motion::Layout)
            .keeping(&[WindowControls]),

            Self::OverviewMove => overview("selection moves to target card").moving(Motion::Scroll),
            Self::OverviewMark => overview("target card marked"),
            Self::OverviewSelect | Self::OverviewDismiss => {
                overview("overview dismissed").moving(Motion::Layout)
            }
            Self::OverviewReorder => overview("marked group in new position").moving(Motion::Drag),
            Self::OverviewScroll => overview("visible cards follow scroll").moving(Motion::Scroll),
            Self::OverviewMute => overview("mute badges updated"),
            Self::OverviewRead => overview("read badges updated"),
            Self::OverviewSession => {
                super::local("marked previews", Palette.shows("session picker visible"))
            }
            Self::OverviewClose => overview("marked cards removed").moving(Motion::Layout),

            Self::PreviewFile => super::request(
                "multiple file links",
                Preview.shows("target path selected"),
                Preview.shows("requested file rendered"),
            ),
            Self::PreviewPage | Self::PreviewEdge => file("requested page visible"),
            Self::PreviewScroll => file("text follows scroll").moving(Motion::Scroll),
            Self::PreviewSave => super::local("open preview", Native.shows("save panel opens")),
            Self::PreviewOpen => super::local("open preview", Native.shows("system viewer opens")),
            Self::PreviewClose => file("preview dismissed"),
            Self::FilePaneOpen => super::local(
                "file preview over a terminal",
                Grid.shows("the same document appears beside its terminal"),
            )
            .moving(Motion::Layout)
            .keeping(&[SidebarTools]),
            Self::FilePaneScroll => super::local(
                "long text in a file pane",
                Preview.shows("the file scrolls in place"),
            )
            .moving(Motion::Scroll)
            .keeping(&[Grid, Header]),
            Self::FilePaneMove => drag(
                "two terminals and a file pane",
                Grid,
                "the file moves beside the target terminal",
            ),
            Self::FilePaneClose => super::local(
                "file pane beside its terminal",
                Grid.shows("the file disappears and its terminal fills the free space"),
            )
            .moving(Motion::Layout)
            .keeping(&[SidebarTools]),

            Self::DisplayChange => super::local(
                "window between displays",
                Grid.shows("grid at the new scale"),
            )
            .moving(Motion::Layout)
            .keeping(&[]),
            #[cfg(target_os = "macos")]
            Self::Hide | Self::Quit => super::local(
                "isolated app window",
                Window.shows("window no longer visible"),
            )
            .moving(Motion::Animation)
            .keeping(&[Native]),
            #[cfg(target_os = "macos")]
            Self::HideOthers | Self::ShowAll => super::local(
                "isolated app windows",
                Native.shows("other windows change visibility"),
            ),
            #[cfg(target_os = "macos")]
            Self::FullScreen => {
                super::local("visible window", Grid.shows("grid fills requested area"))
                    .moving(Motion::Animation)
                    .keeping(&[])
            }
            Self::WindowResize | Self::WindowMaximize => {
                super::local("visible window", Grid.shows("grid at new device size"))
                    .moving(Motion::Layout)
                    .keeping(&[WindowControls])
            }
            Self::WindowDrag => {
                super::local("movable window", Window.shows("window follows pointer"))
                    .moving(Motion::Drag)
                    .keeping(&[Header])
            }
            Self::WindowMinimize | Self::WindowClose => {
                super::local("visible window", Window.shows("window no longer visible"))
                    .moving(Motion::Animation)
                    .keeping(&[Native])
            }
            Self::WindowFocus => {
                super::local("live cursor", Cursor.shows("cursor reflects key window"))
            }
            Self::Wake => super::local(
                "sleeping display",
                Terminal.shows("fresh output after wake"),
            )
            .keeping(&[Grid]),
            Self::Reconnect => super::request(
                "lost remote session",
                Header.shows("connection resuming"),
                Terminal.shows("latest snapshot ready"),
            ),
        }
    }
}

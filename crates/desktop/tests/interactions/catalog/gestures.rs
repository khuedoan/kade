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

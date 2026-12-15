//! Stable action IDs, arguments and metadata shared by the desktop, CLI and Lua.

mod invocation;

pub use invocation::{Invocation, ScrollbackAmount, binding_label};
pub use kade_protocol::api::session::Direction;
use kade_protocol::api::window::SplitDirection;

/// Additional places that can invoke a built-in action.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Origin {
    /// Menu of commands for the focused pane.
    PaneMenu,
    /// An authenticated workspace client.
    Client,
}

/// Which way to move the divider next to the focused pane.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SplitStep {
    /// Give the focused pane more room.
    Grow,
    /// Give the focused pane less room.
    Shrink,
}

/// One entry in the installed action catalog.
struct Entry {
    invocation: &'static str,
    label: &'static str,
    keywords: &'static [&'static str],
    keys: Keys,
}

macro_rules! commands {
    (@keys) => { &[] };
    (@keys $keys:expr) => { $keys };

    (
        $($unit:ident $id:literal $([$($origin:ident),+])? = $label:literal $(search [$($term:literal),*])? $(=> $keys:expr)?,)*
        @parameters
        $($family:ident($ty:ident) $name:literal $([$($source:ident),+])? = $title:literal {
            $($variant:ident $arg:literal = $text:literal $(search [$($keyword:literal),*])? $(=> $binding:expr)?,)+
        })+
    ) => {
        /// A built-in action with the arguments for a palette entry or a default shortcut.
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum Builtin {
            $(#[doc = $label] $unit,)*
            $(#[doc = $title] $family($ty),)+
        }

        impl Builtin {
            /// Choices available to the command palette, in declaration order.
            pub const ALL: &[Self] = &[
                $(Self::$unit,)*
                $($(Self::$family($ty::$variant),)+)+
            ];

            /// Commands are local unless their definition explicitly allows a client.
            #[must_use]
            pub fn allows(self, origin: Origin) -> bool {
                let allowed: &[Origin] = match self {
                    $(Self::$unit => &[$($(Origin::$origin),+)?],)*
                    $(Self::$family(_) => &[$($(Origin::$source),+)?],)+
                };
                allowed.contains(&origin)
            }

            const fn entry(self) -> Entry {
                match self {
                    $(Self::$unit => Entry {
                        invocation: $id,
                        label: $label,
                        keywords: &[$($($term),*)?],
                        keys: commands!(@keys $($keys)?),
                    },)*
                    $($(Self::$family($ty::$variant) => Entry {
                        invocation: concat!($name, " ", $arg),
                        label: $text,
                        keywords: &[$($($keyword),*)?],
                        keys: commands!(@keys $($binding)?),
                    },)+)+
                }
            }

            /// Resolve a complete invocation, including any required argument.
            #[must_use]
            pub fn parse(invocation: &str) -> Option<Self> {
                match invocation {
                    $($id => Some(Self::$unit),)*
                    $($(concat!($name, " ", $arg) => Some(Self::$family($ty::$variant)),)+)+
                    _ => None,
                }
            }
        }
    };
}

impl Builtin {
    /// Stable ID without arguments.
    #[must_use]
    pub fn id(self) -> &'static str {
        let invocation = self.invocation();
        invocation.split_once(' ').map_or(invocation, |(id, _)| id)
    }

    /// Spelling accepted by shortcuts, Lua and desktop control.
    #[must_use]
    pub const fn invocation(self) -> &'static str {
        self.entry().invocation
    }

    /// Display text for menus and search results.
    #[must_use]
    pub const fn label(self) -> &'static str {
        self.entry().label
    }

    /// Additional phrases for palette search.
    #[must_use]
    pub const fn keywords(self) -> &'static [&'static str] {
        self.entry().keywords
    }

    /// The first active binding supplies the shortcut hint.
    #[must_use]
    pub const fn keys(self) -> Keys {
        self.entry().keys
    }
}

type Keys = &'static [&'static str];

const fn platform(default: Keys, mac: Keys) -> Keys {
    if cfg!(target_os = "macos") {
        mac
    } else {
        default
    }
}

commands! {
    OpenCommandPalette "palette.open" [Client] = "Open command palette" => platform(&["Alt Shift ;", "Alt P"], &["Cmd Shift ;", "Cmd Shift P"]),
    GettingStarted "help.getting_started" = "Getting started",
    OpenDiagnostics "diagnostics.open" = "Open diagnostics" search ["sync", "connection", "graphics", "gpu", "renderer"],
    QuickTerminal "terminal.toggle_quick" = "Toggle quick terminal",

    ConnectToHost "host.add" = "Add a machine" search ["connect to host", "pair device", "add host", "invite code", "ssh"],
    RemoteHosts "host.manage" = "Manage machines" search ["remote hosts", "address book", "saved hosts"],
    UseCurrentHostAsHome "host.set_home" = "Use current host as home",
    ShareCurrentHost "host.save_to_home" = "Save machine to home" search ["share current host"],

    ForgetSavedHost "host.forget" = "Forget saved host",
    ForwardTcpPortOrSocket "host.forward" = "Forward TCP port or socket" search ["localhost", "tunnel", "port forwarding"],
    NewTerminal "terminal.new" [Client] = "New terminal" search ["new shell", "new pane"],
    NextHost "host.next" = "Next host",
    PreviousHost "host.previous" = "Previous host",
    DisconnectHost "host.disconnect" = "Disconnect host",

    RenamePane "block.rename" [PaneMenu] = "Rename pane",
    MinimizeFloat "pane.minimize" [PaneMenu, Client] = "Minimize floating pane" => platform(&[], &["Cmd Alt M"]),
    RestoreFloat "pane.restore" [PaneMenu, Client] = "Restore floating pane",
    CloseOtherPanes "pane.close_others" [PaneMenu] = "Close other panes",

    CloseOtherTabs "window.close_others" = "Close other tabs",
    CloseLeftTabs "window.close_left" = "Close tabs to the left",
    CloseRightTabs "window.close_right" = "Close tabs to the right",

    MuteTab "window.mute" = "Mute tab",
    UnmuteTab "window.unmute" = "Unmute tab",
    MarkTabUnread "window.mark_unread" = "Mark tab unread",
    MarkTabRead "window.mark_read" = "Mark tab read",

    ActivitySession "activity.group_by_session" = "Activity by session",
    ActivityPriority "activity.group_by_priority" = "Activity by priority",
    GoToDirectory "directory.open" = "Go to directory" search ["browse folders", "open folder", "cwd", "cd"] =>
        platform(&[], &["Cmd Shift G"]),

    ToggleSidebar "sidebar.toggle" [Client] = "Toggle sidebar" search ["hide sidebar", "show sidebar"] =>
        platform(&["Alt S"], &["Cmd /"]),
    ToggleActivitySidebar "sidebar.toggle_activity" = "Toggle Activity sidebar" search ["notifications sidebar", "show tabs", "bell"],
    FilterSidebar "sidebar.filter" = "Filter sidebar" search ["search sidebar", "filter hosts", "filter tabs"],
    ToggleFocusMode "sidebar.toggle_focus_mode" [Client] = "Toggle Focus Mode" => platform(&["Alt Z"], &[]),
    FindPane "pane.find" [Client] = "Find pane" search ["search panes", "switch pane"] => platform(&["Alt O"], &["Cmd P"]),

    IncreaseFontSize "font.increase" = "Increase terminal font size" search ["larger text"] =>
        platform(&["Ctrl =", "Ctrl Shift ="], &["Cmd =", "Cmd Shift ="]),
    DecreaseFontSize "font.decrease" = "Decrease terminal font size" search ["smaller text"] =>
        platform(&["Ctrl -"], &["Cmd -"]),
    ResetFontSize "font.reset" = "Reset terminal font size" search ["actual size"] => platform(&["Ctrl 0"], &["Cmd 0"]),

    FindTerminalText "terminal.find" [PaneMenu, Client] = "Find terminal text" search ["search scrollback", "search text"] =>
        platform(&["Ctrl Shift F", "Cmd F"], &["Cmd F", "Ctrl Shift F"]),
    CopyBlockId "block.copy_id" [PaneMenu] = "Copy block ID",
    EnterCopyMode "terminal.copy_mode" = "Enter copy mode" => platform(&["Alt Y"], &["Cmd Shift C"]),

    InsertFolder "terminal.insert_folder" [PaneMenu] = "Insert folder",
    InsertFile "terminal.insert_file" [PaneMenu] = "Insert file" search ["upload file", "send file"],

    NewFloatingTerminal "terminal.new_float" = "New floating terminal",
    MinimizeAllFloats "pane.minimize_all" [PaneMenu] = "Minimize all floating panes" => platform(&[], &["Cmd Alt Shift Enter"]),
    MovePaneToNewTab "pane.new_window" [PaneMenu] = "Move pane to new tab",

    InsertHostPath "terminal.insert_path" [PaneMenu] = "Insert host path" => platform(&[], &["Cmd Ctrl I"]),
    RecentHostPaths "terminal.recent_paths" [PaneMenu] = "Recent host paths",
    CopyHostDirectory "directory.copy_path" = "Copy host directory path",
    OpenService "host.open_service" [PaneMenu] = "Open a service in the browser",

    ScrollLineUp "terminal.scroll -1 lines" [Client] = "Scroll up one line",
    ScrollLineDown "terminal.scroll 1 lines" [Client] = "Scroll down one line",
    ScrollHalfPageUp "terminal.scroll -0.5 pages" [Client] = "Scroll up half a page",
    ScrollHalfPageDown "terminal.scroll 0.5 pages" [Client] = "Scroll down half a page",

    DownloadFile "file.download" [PaneMenu] = "Download file" search ["save file"],
    QuickPreview "file.quick_preview" [PaneMenu] = "Quick preview" => platform(&["Alt Shift Q"], &["Cmd Y"]),
    PreviewFile "file.preview" [PaneMenu] = "Preview file" search ["quick look", "quicklook", "pdf", "image viewer"],
    PreviewVisibleFile "file.preview_visible" [PaneMenu] = "Preview visible file" search ["quick look", "quicklook", "preview link"],

    SelectAllScrollback "terminal.select_all" = "Select all scrollback" => platform(&["Ctrl Shift A"], &["Cmd A"]),
    CopyTerminalSelection "terminal.copy" = "Copy terminal selection" =>
        platform(&["Alt C", "Ctrl Shift C", "Cmd C"], &["Cmd C", "Ctrl Shift C"]),
    PasteIntoTerminal "terminal.paste" = "Paste into terminal" =>
        platform(&["Alt V", "Ctrl Shift V", "Cmd V"], &["Cmd V", "Ctrl Shift V"]),
    RetryTerminalConnection "terminal.reconnect" [PaneMenu] = "Retry terminal connection",

    ScrollToTop "terminal.top" [Client] = "Scroll to top" => platform(&[], &["Cmd Home"]),
    ScrollToBottom "terminal.bottom" [Client] = "Scroll to bottom" => platform(&[], &["Cmd End"]),
    PreviousPrompt "terminal.previous_prompt" [Client] = "Previous prompt" => platform(&["Alt ↑"], &["Cmd Up", "Alt ↑"]),
    NextPrompt "terminal.next_prompt" [Client] = "Next prompt" => platform(&["Alt ↓"], &["Cmd Down", "Alt ↓"]),

    SwitchTab "window.find" [Client] = "Switch tab" => platform(&["Alt Shift W"], &[]),
    TabOverview "window.overview" [Client] = "Tab overview" search ["tab peek", "tab previews", "all tabs"] => platform(&["Alt G"], &[]),

    PickWorktree "worktree.select" = "Pick worktree",
    ProjectAgents "project.agents" = "Project agents",
    SwitchSession "session.find" [Client] = "Switch session" search ["session picker", "search sessions"] => platform(&["Alt M"], &[]),
    NextSession "session.next" = "Next session",
    PreviousSession "session.previous" = "Previous session",
    MoveTabNextSession "window.next_session" = "Move tab to next session",
    MoveTabPreviousSession "window.previous_session" = "Move tab to previous session",

    NewSession "session.new" = "New session" => platform(&[], &["Cmd N"]),
    RenameSession "session.rename" = "Rename session",
    RemoveEmptySession "session.remove" = "Remove empty session",
    CloseSession "session.close" = "Close session",
    MoveSessionEarlier "session.move_up" = "Move session up" search ["up", "earlier"],
    MoveSessionLater "session.move_down" = "Move session down" search ["down", "later"],
    MoveTabToSession "window.move_to_session" = "Move tab to session",

    Activity "activity.show" = "Activity" search ["notifications", "program status"] => platform(&["Alt A"], &["Cmd ."]),

    OpenTabWindow "window.detach" = "Open tab in new window",
    NewTab "window.new" [Client] = "New tab" => platform(&["Alt T"], &["Cmd T"]),
    RenameTab "window.rename" = "Rename tab",
    CloseTab "window.close" = "Close tab" => platform(&[], &["Cmd Alt W"]),
    ClosePane "block.close" [PaneMenu] = "Close pane" => platform(&["Alt W"], &["Cmd W"]),

    RequestPaneControl "terminal.request_control" [PaneMenu] = "Request pane control",
    TakePaneControl "terminal.take_control" [PaneMenu] = "Take pane control",
    ReleasePaneControl "terminal.release_control" [PaneMenu] = "Release pane control",

    UndoClose "workspace.undo" = "Undo close" search ["reopen", "recover tab"] => platform(&[], &["Cmd Shift T"]),
    RemoveEmptyTab "window.remove" = "Remove empty tab",
    MovePaneToTab "pane.pick_window" [PaneMenu] = "Move pane to tab" search ["move to tab"],
    FloatOrDockPane "pane.toggle_float" [PaneMenu, Client] = "Float or dock pane" search ["floating pane", "detach pane"] =>
        platform(&[], &["Cmd Alt Enter"]),

    PreviousTab "window.previous" [Client] = "Previous tab" =>
        platform(&["Alt ["], &["Cmd [", "Ctrl Shift Tab"]),
    NextTab "window.next" [Client] = "Next tab" => platform(&["Alt ]"], &["Cmd ]", "Ctrl Tab"]),
    NavigateBack "history.back" = "Navigate back" => platform(&["Alt U"], &["Cmd Alt ["]),
    NavigateForward "history.forward" = "Navigate forward" => platform(&["Alt I"], &["Cmd Alt ]"]),
    MoveTabEarlier "window.move_left" [Client] = "Move tab earlier" => platform(&[], &["Ctrl Shift Up"]),
    MoveTabLater "window.move_right" [Client] = "Move tab later" => platform(&[], &["Ctrl Shift Down"]),

    ZoomOrRestorePane "pane.toggle_zoom" [PaneMenu, Client] = "Zoom or restore pane" search ["maximize pane", "unzoom", "restore splits"] =>
        platform(&["Alt F"], &["Cmd Shift Enter"]),
    NextPane "pane.next" [Client] = "Next pane" => platform(&["Alt N"], &["Alt Tab"]),
    PreviousPane "pane.previous" [Client] = "Previous pane",

    MovePanePreviousTab "pane.previous_window" = "Move pane to previous tab" => platform(&["Alt Shift ["], &["Cmd Shift ["]),
    MovePaneNextTab "pane.next_window" = "Move pane to next tab" => platform(&["Alt Shift ]"], &["Cmd Shift ]"]),
    LastTab "window.last" = "Last tab",
    FullScreen "app.fullscreen" = "Fullscreen",
    NewWindow "app.new_window" = "New window" => platform(&[], &["Cmd Shift N"]),
    Quit "app.quit" = "Quit" => platform(&["Alt Q"], &[]),
    OpenSettings "settings.open" = "Settings" search ["preferences", "theme", "fonts", "shortcuts"] =>
        platform(&["Alt ,"], &["Cmd ,"]),
    OpenConfig "config.open" = "Open configuration",
    ReloadConfig "config.reload" = "Reload configuration",
    CheckForUpdates "app.check_for_updates" = "Check for updates" search ["update channel", "release", "rollback"],

    BalanceSplits "pane.balance" [Client] = "Balance splits" search ["equalize", "reset splits"],

    PreferSideBySideSplits "pane.prefer_side_by_side" [Client] = "Prefer side-by-side splits" => platform(&["Alt B"], &[]),
    PreferStackedSplits "pane.prefer_stacked" [Client] = "Prefer stacked splits",

    @parameters
    Split(SplitDirection) "pane.split" [PaneMenu, Client] = "Split the focused pane." {
        Left "left" = "Split pane left" => platform(&[], &["Cmd Shift Left"]),
        Up "up" = "Split pane up" => platform(&[], &["Cmd Shift Up"]),
        BestFit "best" = "Split pane best fit" => platform(&["Alt Enter"], &["Cmd Enter", "Alt Enter"]),
        Right "right" = "Split pane right" search ["split right"] => platform(&[], &["Cmd D"]),
        Down "down" = "Split pane down" search ["split down"] => platform(&[], &["Cmd Shift D"]),
    }
    Focus(Direction) "pane.focus" [Client] = "Focus a neighboring pane." {
        Left "left" = "Focus left" =>
            platform(&["Alt H", "Alt Left"], &["Cmd H", "Cmd Alt Left"]),
        Right "right" = "Focus right" =>
            platform(&["Alt L", "Alt Right"], &["Cmd L", "Cmd Alt Right"]),
        Up "up" = "Focus above" => platform(&["Alt K"], &["Cmd K", "Cmd Alt Up"]),
        Down "down" = "Focus below" => platform(&["Alt J"], &["Cmd J", "Cmd Alt Down"]),
    }
    Move(Direction) "pane.move" [Client] = "Swap the focused pane and its neighbor." {
        Left "left" = "Move left" => platform(&["Alt Shift H"], &["Cmd Shift H"]),
        Down "down" = "Move down" => platform(&["Alt Shift J"], &["Cmd Shift J"]),
        Up "up" = "Move up" => platform(&["Alt Shift K"], &["Cmd Shift K"]),
        Right "right" = "Move right" => platform(&["Alt Shift L"], &["Cmd Shift L"]),
    }
    Resize(SplitStep) "pane.resize" [Client] = "Change the focused pane size." {
        Grow "grow" = "Grow split" => platform(&["Alt ="], &[]),
        Shrink "shrink" = "Shrink split" => platform(&["Alt -"], &[]),
    }
}

pub(super) enum ModeCommand<'name> {
    Enter(&'name str),
    Exit,
    ExitAll,
}

impl<'name> ModeCommand<'name> {
    pub(super) fn parse(name: &'name str) -> Option<Self> {
        match name {
            "mode.exit" => Some(Self::Exit),
            "mode.exit_all" => Some(Self::ExitAll),
            _ => name.strip_prefix("mode.enter ").map(Self::Enter),
        }
    }
}

#[cfg(test)]
mod tests;

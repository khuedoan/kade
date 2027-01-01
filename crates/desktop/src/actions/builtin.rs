use super::dispatch::ActionPolicy::{ClosePaneList, KeepPalette, WindowOnly, Workspace};
use super::dispatch::{Dispatch, Unavailable, ensure, require};
use crate::actions::{
    ClipboardAction, ConnectionEntry, DirectoryAction, FileEntry, ForwardAction, HostAction,
    NameEntry, OtherTabs, Page, Palette, ScrollAction, SessionAction, SessionTabs, SharedAction,
    TabMark,
};
use crate::blocks::preview::{PreviewRequest, Target};
use crate::components::navigation::PaneBounds;
use crate::cycle::Cycle;
use crate::hosts::saved::{self, SavedPage};
use crate::layout::Navigation;
use crate::onboarding::{Guide, Topic};
use crate::sidebar::filter::Choice;
use crate::sidebar::{Change, Sidebar};
use crate::window::Desktop;
use crate::window::overlay::Overlay;
use crate::workspace::WorkspaceView;
use crate::workspace::split_resize::Adjustment;
use crate::{settings, updates};
use gpui::Context;
use kade_client::PaneId;
use kade_config::ActivityGroup;
use kade_config::commands::Builtin;
use kade_protocol::api::window::{PanePlacement, SplitAxis};
use kade_protocol::terminal::Claim;
use kade_terminal::{ScrollbackAmount, ScrollbackEdge};

impl Dispatch<'_, '_> {
    #[expect(
        clippy::too_many_lines,
        reason = "The exhaustive match keeps each command's admission and effect together."
    )]
    pub(super) fn resolve_builtin(self, builtin: Builtin) -> Result<(), Unavailable> {
        #[cfg_attr(
            not(test),
            expect(clippy::enum_glob_use, reason = "The labels are built-in commands")
        )]
        use Builtin::*;

        let app = self.desktop();
        let workspace = &app.workspace;
        let active = workspace.active_tab_in_scope();
        let tab = workspace.tabs().current().id;
        let layout = workspace.layout();
        let target = workspace.pane_target();
        let focused = workspace.focused_pane();
        let connected = workspace.catalog().connected();
        let native = workspace.view().native_io();
        let w = self.window;
        let width = Desktop::window_width(w);

        match builtin {
            SwitchSession => {
                ensure(connected || app.overlay.session_search_available())?;
                self.apply(Workspace, |app, _, cx| app.open_session_picker(None, cx))
            }
            NextSession => self.adjacent_session_action(Cycle::Next),
            PreviousSession => self.adjacent_session_action(Cycle::Previous),
            MoveTabNextSession => self.move_tab_session_action(Cycle::Next),
            MoveTabPreviousSession => self.move_tab_session_action(Cycle::Previous),
            MoveSessionEarlier => self.order_session_action(None, -1),
            MoveSessionLater => self.order_session_action(None, 1),
            CloseSession => {
                let (id, _) = require(workspace.scoped_session())?;
                self.close_session_action(id)
            }
            NewSession => {
                ensure(connected)?;
                self.apply(Workspace, |app, _, _| {
                    let Desktop {
                        input,
                        overlay,
                        workspace,
                        ..
                    } = app;
                    overlay.edit_session(workspace, input, None);
                })
            }
            RenameSession => self.manage_sessions_action(SessionAction::Rename),
            RemoveEmptySession => self.manage_sessions_action(SessionAction::Remove),
            MoveTabToSession => {
                let id = require(workspace.movable_session_tab())?;
                self.show_page(Page::TabSession(SessionTabs::Active(id)))
            }

            SwitchTab => self.apply(Workspace, |app, _, cx| app.open_tab_picker(None, cx)),
            TabOverview => self.apply(Workspace, |app, _, _| app.open_tab_overview()),
            NewTab => {
                ensure(workspace.can_add_tab() && connected)?;
                self.apply(Workspace, |app, _, cx| {
                    app.sidebar.compact_open = false;
                    app.new_tab(None, cx);
                })
            }
            OpenTabWindow => {
                let id = require(workspace.active_editor().filter(|_| active))?.id;
                self.apply(Workspace, |app, _, cx| app.open_tab_window_by_id(id, cx))
            }
            RenameTab => {
                if !active {
                    return Err(Unavailable);
                }
                self.rename_tab_action(tab)
            }
            CloseTab => {
                ensure(active)?;
                self.close_tabs_action(&[tab])
            }
            CloseOtherTabs => self.close_sibling_tabs_action(OtherTabs::All),
            CloseLeftTabs => self.close_sibling_tabs_action(OtherTabs::Left),
            CloseRightTabs => self.close_sibling_tabs_action(OtherTabs::Right),
            RemoveEmptyTab => {
                ensure(active && workspace.can_remove_tab())?;
                self.apply(Workspace, |app, _, cx| {
                    if app.workspace.remove_empty_tab(tab) {
                        app.show_tab(app.workspace.tabs().active(), cx);
                        app.workspace.save();
                    }
                })
            }
            UndoClose => self.undo_action(),
            MuteTab => self.mark_tab_action(None, TabMark::Mute),
            UnmuteTab => self.mark_tab_action(None, TabMark::Unmute),
            MarkTabUnread => self.mark_tab_action(None, TabMark::Unread),
            MarkTabRead => self.mark_tab_action(None, TabMark::Read),
            LastTab => self.apply(Workspace, |app, _, cx| app.last_tab(cx)),
            PreviousTab => self.step_tab_action(-1),
            NextTab => self.step_tab_action(1),
            MoveTabEarlier | MoveTabLater => {
                let step = if builtin == MoveTabEarlier { -1 } else { 1 };
                let position = require(workspace.move_target(tab, step).filter(|_| active))?;
                self.apply(Workspace, |app, _, _| {
                    let Desktop {
                        feedback,
                        workspace,
                        ..
                    } = app;
                    workspace.move_selection(feedback, &[tab], position);
                })
            }

            FindPane => self.apply(Workspace, |app, _, cx| app.open_pane_picker(cx)),
            NewTerminal if layout.is_empty() => {
                ensure(active && connected)?;
                self.apply(Workspace, |app, _, cx| app.replace_empty_tab(cx))
            }
            NewTerminal => {
                let axis = layout.next_split_axis();
                ensure(active && workspace.can_split())?;
                self.apply(Workspace, |app, _, _| app.add_terminal(axis, None))
            }
            NewFloatingTerminal => {
                let axis = layout.next_split_axis();
                ensure(active && workspace.can_add_float(&app.sidebar, width))?;
                self.apply(Workspace, |app, w, cx| {
                    app.add_terminal(axis, Some(app.dims(w, cx)));
                })
            }
            Split(direction) => {
                ensure(active && workspace.can_split())?;
                self.apply(Workspace, |app, w, cx| app.split_pane(direction, w, cx))
            }
            MovePaneToTab => {
                let pane = require(focused.filter(|_| workspace.has_move_destination()))?;
                self.show_page(Page::MovePane(pane))
            }
            MovePanePreviousTab => self.move_to_tab_action(|index| index?.checked_sub(1)),
            MovePaneNextTab => self.move_to_tab_action(|index| Some(index? + 1)),
            MovePaneToNewTab => {
                if focused.is_none() || !workspace.can_add_tab() {
                    return Err(Unavailable);
                }
                let change = require(workspace.resolve_pane_detach())?;
                self.apply(Workspace, |app, _, cx| app.move_pane(&change, cx))
            }
            RenamePane => {
                let pane = require(focused)?;
                ensure(connected)?;
                self.show_page(Page::Entry(NameEntry::Pane(pane)))
            }
            ClosePane => self.close_focused_pane_action(),
            CloseOtherPanes => self.close_other_panes_action(),
            RequestPaneControl => self.claim_pane_action(Claim::Request),
            TakePaneControl => self.claim_pane_action(Claim::Take),
            ReleasePaneControl => self.claim_pane_action(Claim::Release),
            RetryTerminalConnection => {
                let id = require(focused)?;
                ensure(workspace.panes()[&id].status.can_retry())?;
                self.apply(Workspace, |app, _, _| {
                    let Desktop {
                        settings,
                        workspace,
                        ..
                    } = app;
                    workspace.retry_pane(settings, id);
                })
            }
            CopyBlockId => {
                let block = require(workspace.panes()[&require(focused)?].process)?.block;
                self.apply(Workspace, |Desktop { workspace, .. }, _, cx| {
                    workspace.view().write_clipboard(block.to_string(), cx);
                })
            }
            MinimizeFloat => {
                let available = active
                    && matches!(target, Some(Target::Terminal(_)))
                    && layout.focused_is_floating()
                    && workspace.can_edit_floating();
                ensure(available)?;
                self.apply(Workspace, |app, _, cx| app.minimize_floats(false, cx))
            }
            MinimizeAllFloats => {
                let available =
                    active && layout.has_floating_panes() && workspace.can_edit_floating();
                ensure(available)?;
                self.apply(Workspace, |app, _, cx| app.minimize_floats(true, cx))
            }
            RestoreFloat => {
                let id = require(layout.last_minimized())?;
                ensure(active && workspace.can_edit_floating())?;
                self.apply(Workspace, |app, _, cx| app.focus_id(id, cx))
            }
            FloatOrDockPane => {
                let available = active
                    && matches!(target, Some(Target::Terminal(_)))
                    && app.can_toggle_floating(w);
                ensure(available)?;
                self.apply(Workspace, |app, w, cx| {
                    let (width, height) = app.dims(w, cx);
                    app.rearrange_panes(w, |app| app.toggle_floating_pane(width, height));
                })
            }
            Resize(step) => self.resize_action(Adjustment::Step(step)),
            BalanceSplits => {
                ensure(focused.is_some() && workspace.active_editor().is_some())?;
                self.apply(Workspace, |app, w, _| {
                    app.rearrange_panes(w, Desktop::balance_splits);
                })
            }
            Focus(direction) => self.focus_neighbor(Navigation::Direction(direction)),
            NextPane => self.focus_neighbor(Navigation::Cycle(Cycle::Next)),
            PreviousPane => self.focus_neighbor(Navigation::Cycle(Cycle::Previous)),
            Move(direction) => {
                let source = require(target)?.id();
                let destination = require(workspace.pane_neighbor(
                    Navigation::Direction(direction),
                    app.grid.pane_viewport.size,
                ))?;
                ensure(workspace.can_swap_panes(source, destination))?;
                self.apply(Workspace, |app, _, cx| {
                    app.place_pane(source, destination, PanePlacement::Swap, cx);
                })
            }
            ZoomOrRestorePane => {
                ensure(active && !layout.is_empty())?;
                self.apply(Workspace, |app, w, _| {
                    app.rearrange_panes(w, |app| {
                        app.workspace.toggle_zoom();
                        app.publish_selection();
                        app.workspace.save();
                    });
                })
            }
            PreferSideBySideSplits | PreferStackedSplits => {
                let axis = if builtin == PreferSideBySideSplits {
                    SplitAxis::Horizontal
                } else {
                    SplitAxis::Vertical
                };
                ensure(active)?;
                self.apply(Workspace, |Desktop { workspace, .. }, _, _| {
                    workspace.prefer_split(axis);
                })
            }
            NavigateBack | NavigateForward => {
                let step = if builtin == NavigateBack { -1 } else { 1 };
                self.apply(Workspace, |app, w, cx| app.step_focus(step, w, cx))
            }

            SelectAllScrollback => self.clipboard_action(ClipboardAction::SelectAll),
            CopyTerminalSelection => self.clipboard_action(ClipboardAction::Copy),
            PasteIntoTerminal => self.clipboard_action(ClipboardAction::Paste),
            FindTerminalText => {
                let pane = require(focused)?;
                self.apply(ClosePaneList, |app, _, _| {
                    let Desktop {
                        input,
                        overlay,
                        workspace,
                        ..
                    } = app;
                    overlay.open_find(workspace, input, pane);
                })
            }
            EnterCopyMode => {
                let pane = require(focused)?;
                self.apply(ClosePaneList, |app, _, cx| {
                    let Desktop {
                        feedback,
                        input,
                        workspace,
                        ..
                    } = app;
                    if let Err(error) = input.enter_copy_mode(workspace, pane) {
                        feedback.show(format!("Cannot enter copy mode. {error}"), cx);
                    }
                })
            }
            ScrollLineUp => self.scroll_action(ScrollAction::By(ScrollbackAmount::Lines(-1))),
            ScrollLineDown => self.scroll_action(ScrollAction::By(ScrollbackAmount::Lines(1))),
            ScrollHalfPageUp => {
                self.scroll_action(ScrollAction::By(ScrollbackAmount::PageFraction(-0.5)))
            }
            ScrollHalfPageDown => {
                self.scroll_action(ScrollAction::By(ScrollbackAmount::PageFraction(0.5)))
            }
            ScrollToTop => self.scroll_action(ScrollAction::Edge(ScrollbackEdge::Top)),
            ScrollToBottom => self.scroll_action(ScrollAction::Edge(ScrollbackEdge::Bottom)),
            PreviousPrompt => self.scroll_action(ScrollAction::Prompt { older: true }),
            NextPrompt => self.scroll_action(ScrollAction::Prompt { older: false }),

            PickWorktree => {
                let pane =
                    require(focused.filter(|_| native && workspace.can_add_tab() && connected))?;
                let process = require(workspace.panes()[&pane].process)?;
                self.apply(Workspace, |app, _, cx| {
                    let Desktop {
                        input,
                        overlay,
                        workspace,
                        ..
                    } = app;
                    overlay.pick_worktree(workspace, input, process, cx);
                })
            }
            GoToDirectory => self.browse_directory(DirectoryAction::OpenTab, "~"),
            InsertHostPath => {
                self.browse_directory(DirectoryAction::Insert(require(focused)?), "~")
            }
            CopyHostDirectory => self.browse_directory(DirectoryAction::Copy, "~"),
            RecentHostPaths => {
                let id = require(focused)?;
                ensure(!app.previews.recent_paths.is_empty())?;
                self.show_page(Page::RecentHostPaths(id))
            }
            InsertFile | InsertFolder => {
                let folder = builtin == InsertFolder;
                let available = native && workspace.can_insert_file(&app.input);
                ensure(available)?;
                self.apply(Workspace, |app, _, cx| app.insert_file(folder, cx))
            }
            DownloadFile | PreviewFile => {
                let entry = if builtin == DownloadFile {
                    FileEntry::Download
                } else {
                    FileEntry::Preview
                };
                let available = if builtin == DownloadFile {
                    workspace.host().is_remote()
                } else {
                    native && focused.is_some()
                };
                ensure(available)?;
                self.apply(Workspace, |app, _, _| {
                    let Desktop {
                        input,
                        overlay,
                        workspace,
                        ..
                    } = app;
                    overlay.open_file_path(workspace, input, focused, entry);
                })
            }
            PreviewVisibleFile => {
                let pane = require(focused.filter(|_| native))?;
                self.apply(Workspace, |app, _, cx| {
                    app.preview_files(Some(pane), PreviewRequest::Pick, cx);
                })
            }
            QuickPreview => {
                let pane = require(focused.filter(|_| native))?;
                self.apply(Workspace, |app, w, cx| {
                    app.preview_files(Some(pane), PreviewRequest::Point(w.mouse_position()), cx);
                })
            }
            OpenService => {
                let pane = require(focused)?;
                self.apply(Workspace, |app, _, cx| {
                    let Desktop {
                        input,
                        overlay,
                        workspace,
                        ..
                    } = app;
                    overlay.discover_services(workspace, input, pane, cx);
                })
            }
            ForwardTcpPortOrSocket => self.forward_port(&ForwardAction::Open),

            ConnectToHost => {
                let entry = if app.machines.access.pairing() {
                    ConnectionEntry::Invite
                } else {
                    ConnectionEntry::Address
                };
                ensure(app.machines.access.remote())?;
                self.show_page(Page::Connect(entry))
            }
            RemoteHosts | ForgetSavedHost => {
                let intent = if builtin == RemoteHosts {
                    HostAction::Open
                } else {
                    HostAction::Forget
                };
                self.apply(Workspace, |app, _, cx| {
                    saved::show(app, SavedPage::Picker(intent), cx);
                })
            }
            NextHost => self.step_host_action(Cycle::Next),
            PreviousHost => self.step_host_action(Cycle::Previous),
            DisconnectHost => self.apply(Workspace, |app, w, cx| {
                let Desktop {
                    input,
                    machines,
                    workspace,
                    ..
                } = app;
                machines.disconnect_host(workspace, input, w, cx);
            }),
            UseCurrentHostAsHome | ShareCurrentHost => {
                let intent = if builtin == UseCurrentHostAsHome {
                    SharedAction::UseHome
                } else {
                    SharedAction::ShareHost
                };
                ensure(native)?;
                self.apply(Workspace, |Desktop { workspace, .. }, _, cx| {
                    workspace.shared_action(intent, cx);
                })
            }
            ToggleSidebar => {
                let available = app.sidebar.can_dock_sidebar(width)
                    || (app.sidebar.focus_mode().is_some() && active);
                ensure(available)?;
                self.apply(Workspace, |app, _, cx| app.toggle_sidebar(cx))
            }
            ToggleActivitySidebar => {
                ensure(app.sidebar.can_dock_sidebar(width) || app.sidebar.compact_open)?;
                self.apply(Workspace, |app, _, cx| {
                    app.show_sidebar(!app.machines.activity_sidebar_open(cx), cx);
                })
            }
            FilterSidebar => {
                ensure(app.sidebar.can_dock_sidebar(width) || app.sidebar.compact_open)?;
                self.apply(Workspace, |app, _, cx| app.filter_sidebar(cx))
            }
            ToggleFocusMode => self.apply(Workspace, |app, _, _| {
                app.cancel_sidebar_resize();
                app.sidebar.toggle_focus_mode();
                app.sidebar.edge_controls_visible = false;
            }),
            ActivitySession | ActivityPriority => {
                let group = if builtin == ActivitySession {
                    ActivityGroup::Session
                } else {
                    ActivityGroup::Priority
                };
                self.apply(Workspace, |app, _, cx| {
                    app.machines
                        .choose_sidebar_option(&mut app.sidebar, Choice::Group(group), cx);
                    app.show_activity(cx);
                })
            }
            Activity => self.apply(Workspace, |app, _, cx| app.show_activity(cx)),
            ProjectAgents => {
                ensure(workspace.current_session().is_some())?;
                self.apply(Workspace, |app, _, cx| app.show_project_agents(cx))
            }

            QuickTerminal => self.apply(Workspace, |app, _, cx| app.toggle_quick_terminal(cx)),
            GettingStarted => self.show_page(Page::GettingStarted(Guide::Topic(Topic::Home))),
            OpenCommandPalette => self.apply(KeepPalette, |app, _, cx| app.toggle_palette(cx)),
            OpenDiagnostics => self.apply(WindowOnly, |app, w, cx| {
                let Desktop {
                    diagnostics,
                    settings,
                    workspace,
                    ..
                } = app;
                diagnostics.open(workspace, settings.ui(), w, cx);
            }),
            IncreaseFontSize => self.apply(WindowOnly, |Desktop { settings, .. }, _, _| {
                settings.adjust_font(1);
            }),
            DecreaseFontSize => self.apply(WindowOnly, |Desktop { settings, .. }, _, _| {
                settings.adjust_font(-1);
            }),
            ResetFontSize => self.apply(WindowOnly, |Desktop { settings, .. }, _, _| {
                settings.adjust_font(0);
            }),
            FullScreen => self.apply(WindowOnly, |_, w, _| w.toggle_fullscreen()),
            NewWindow => {
                ensure(native)?;
                self.apply(WindowOnly, Desktop::new_window)
            }
            Quit => self.apply(WindowOnly, |_, _, cx| cx.quit()),
            CheckForUpdates => self.apply(WindowOnly, |_, _, cx| updates::show(cx)),
            OpenSettings => self.apply(WindowOnly, |Desktop { feedback, .. }, _, cx| {
                if let Err(error) = settings::open_settings(cx) {
                    feedback.show(format!("Cannot open settings. {error:#}"), cx);
                }
            }),
            OpenConfig => self.apply(WindowOnly, |Desktop { feedback, .. }, _, cx| {
                if let Err(error) = settings::open_config(cx) {
                    feedback.show(format!("Cannot open config.lua. {error:#}"), cx);
                }
            }),
            ReloadConfig => self.apply(WindowOnly, |_, _, cx| settings::reload(cx)),
        }
    }

    fn focus_neighbor(self, step: Navigation) -> Result<(), Unavailable> {
        let app = self.desktop();
        let pane = require(
            app.workspace
                .pane_neighbor(step, app.grid.pane_viewport.size),
        )?;
        self.apply(Workspace, |app, _, cx| match step {
            Navigation::Direction(_) => app.focus_id(pane, cx),
            Navigation::Cycle(_) => app.focus_visible_id(pane, cx),
        })
    }
}

impl Desktop {
    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.cancel_sidebar_resize();

        match self.sidebar.toggle() {
            Change::FocusMode => self.input.exit_copy_mode(&mut self.workspace),
            Change::OpenedTabs => self
                .sidebar
                .remember_tabs(&self.settings, &mut self.workspace),
            Change::ClosedTabs => {
                self.machines.set_activity_sidebar(false, cx);
                self.sidebar
                    .remember_tabs(&self.settings, &mut self.workspace);
            }
        }
    }

    fn show_sidebar(&mut self, activity: bool, cx: &mut Context<Self>) {
        self.machines.set_activity_sidebar(activity, cx);
        if !self.sidebar.compact_open {
            self.sidebar.open_tabs(&self.settings, &mut self.workspace);
        }
    }

    fn filter_sidebar(&mut self, cx: &mut Context<Self>) {
        self.show_sidebar(false, cx);
        self.overlay.open_palette(
            &mut self.workspace,
            &mut self.input,
            Palette {
                page: Page::SidebarFilter,
                query: self.machines.sidebar_filter(cx).to_owned().into(),
                ..Palette::default()
            },
        );
    }
}

impl Overlay {
    fn session_search_available(&self) -> bool {
        match self.palette.as_ref().map(|p| &p.page) {
            Some(Page::Commands(search)) => {
                !search.sessions.other.is_empty() || !search.hosts.is_empty()
            }
            _ => true,
        }
    }
}

impl WorkspaceView {
    fn pane_neighbor(&self, step: Navigation, (width, height): (i32, i32)) -> Option<PaneId> {
        if !self.active_tab_in_scope()
            || (matches!(step, Navigation::Direction(_)) && (width <= 0 || height <= 0))
        {
            return None;
        }

        self.display_layout()
            .navigation_target(step, PaneBounds::new(width, height))
    }

    fn can_add_float(&self, sidebar: &Sidebar, width: i32) -> bool {
        self.catalog().connected()
            && !self.layout().is_empty()
            && self.layout().has_room_for_float()
            && sidebar.focus_mode().is_none()
            && self.can_edit_floating()
            && !sidebar.compact_layout(width)
    }
}

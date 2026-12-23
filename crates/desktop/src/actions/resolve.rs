#[cfg(target_os = "macos")]
use super::dispatch::ActionPolicy::WindowOnly;
use super::dispatch::ActionPolicy::{HandlerNotifies, KeepPalette, Workspace};
use super::dispatch::{Dispatch, Unavailable, ensure, require};
use crate::actions::{Command, Confirmation, NameEntry, Page, Palette, PaneTarget, TabMark};
use crate::blocks::preview::{PreviewRequest, Target};
use crate::hosts::saved::{self, SavedPage};
use crate::hosts::sessions as remote_sessions;
use crate::onboarding::{Guide as Onboarding, Outcome, Setup};
#[cfg(target_os = "macos")]
use crate::platform::macos::SessionLink;
use crate::tabs::close::CloseRequest;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use crate::workspace::split_resize::Adjustment;
use crate::{connection, platform};
use gpui::{AppContext as _, Context};
use kade_client::workspace::SessionSave;
use kade_protocol::{SessionId, WindowId};
use std::sync::Arc;

impl Dispatch<'_, '_> {
    #[expect(
        clippy::too_many_lines,
        reason = "The exhaustive match keeps each command's admission and effect together."
    )]
    pub(super) fn resolve(self, command: &Command) -> Result<(), Unavailable> {
        #[cfg_attr(
            not(test),
            expect(clippy::enum_glob_use, reason = "The labels are desktop commands")
        )]
        use Command::*;

        let app = self.desktop();
        let workspace = &app.workspace;
        let native = workspace.view().native_io();
        let connected = workspace.catalog().connected();
        let active = workspace.active_tab_in_scope();
        match *command {
            Action(builtin) => self.resolve_builtin(builtin),
            CloseListedSession(id) => self.close_session_action(id),
            BrowseSession(id) => {
                let available = workspace.catalog().sessions().is_none()
                    || workspace.catalog().session_name(id).is_some();
                ensure(available)?;
                self.apply(Workspace, |app, _, cx| app.browse_session(id, cx))
            }
            #[cfg(target_os = "macos")]
            CopySessionLink(id) => {
                let link = require(SessionLink::current(
                    workspace.host(),
                    workspace.catalog(),
                    id,
                ))?;
                self.apply(WindowOnly, |_, _, cx| link.copy(cx))
            }
            BrowseHostSession { host, session } => self.try_apply(Workspace, |app, w, cx| {
                app.browse_host_session(host, session, w, cx)
            }),
            BrowseRemoteSession { ref host, session } => {
                ensure(native && app.machines.access.saved(host))?;
                self.apply(Workspace, |app, _, cx| {
                    remote_sessions::open(app, host, session, cx);
                })
            }
            EditSession(id) => {
                ensure(connected && workspace.catalog().session_name(id).is_some())?;
                self.apply(Workspace, |app, _, _| {
                    let Desktop {
                        input,
                        overlay,
                        workspace,
                        ..
                    } = app;
                    overlay.edit_session(workspace, input, Some(id));
                })
            }
            SaveSession(ref save) => {
                ensure(
                    workspace
                        .catalog()
                        .check_session_save(workspace.host(), save)
                        .is_ok(),
                )?;
                self.apply(Workspace, |app, _, _| {
                    let Desktop {
                        input,
                        workspace,
                        feedback,
                        ..
                    } = app;
                    let result = match save {
                        SessionSave::Rename(id, name) => {
                            workspace.rename_session(*id, name.clone())
                        }
                        SessionSave::Create(name) => {
                            workspace.create_session(input, name.clone(), None)
                        }
                    };
                    if let Err(error) = result {
                        feedback.defer(error.to_string());
                    }
                })
            }
            DeleteSession(id) => {
                ensure(workspace.catalog().empty_session(id))?;
                self.apply(Workspace, |app, _, _| {
                    let Desktop {
                        feedback,
                        workspace,
                        ..
                    } = app;
                    let edit = workspace.catalog().delete_session(id);
                    workspace.update_tab(feedback, edit);
                })
            }
            OrderSession(id, step) => self.order_session_action(Some(id), step),
            ShowAllTabs => self.apply(Workspace, |app, _, cx| {
                app.show_session(None, cx);
                app.open_tab_picker(None, cx);
            }),
            PickTabSession(ref tabs) => {
                ensure(workspace.can_assign_session(tabs))?;
                self.apply(Workspace, |app, _, _| {
                    let Desktop {
                        input,
                        overlay,
                        workspace,
                        ..
                    } = app;
                    overlay.open_palette(
                        workspace,
                        input,
                        Palette::new(Page::TabSession(tabs.clone())),
                    );
                })
            }
            AssignTabSession(ref tabs, session) => {
                ensure(workspace.has_session_destination(session))?;
                let selection = require(workspace.session_selection(tabs))?;
                self.apply(Workspace, |app, _, _| {
                    let Desktop {
                        feedback,
                        workspace,
                        ..
                    } = app;
                    workspace.assign_session(feedback, selection, session);
                })
            }

            OpenTab(target) => self.select_tab_action(target),
            JumpToTab(position) => {
                let target = require(workspace.listed_target(|_| Some(position)))?;
                self.select_tab_action(target)
            }
            OpenHostTab { host, target } => self.try_apply(HandlerNotifies, |app, w, cx| {
                app.open_host_tab(host, target, w, cx)
            }),
            OtherHostSession {
                host,
                target,
                action,
            } => self.other_session_action(host, target, action),
            OtherHostTab {
                host,
                target,
                action,
            } => self.other_tab_action(host, target, action),
            NewSessionTab(id) => {
                let available = workspace.can_add_tab()
                    && connected
                    && workspace.catalog().session_name(id).is_some();
                ensure(available)?;
                self.apply(Workspace, |app, _, cx| {
                    app.new_tab_in(None, Some(id), cx);
                })
            }
            NewInDirectory(ref path) => {
                ensure(workspace.can_add_tab() && connected)?;
                self.apply(Workspace, |app, _, cx| app.new_tab(Some(path.clone()), cx))
            }
            CloseListedTab(target) => self.close_tabs_action(&[target]),
            MarkTab(target, mark) => self.mark_tab_action(Some(target), mark),
            OpenTabRename(target) => self.rename_tab_action(target),
            SetTabName(target, ref name) => {
                require(workspace.catalog().live_window(target))?;
                self.apply(Workspace, |app, _, _| {
                    let Desktop {
                        feedback,
                        workspace,
                        ..
                    } = app;
                    workspace.rename_tab(feedback, target, name.clone());
                })
            }

            MovePaneToIndex(position) => self.move_to_tab_action(|_| Some(position)),
            MovePane { source, target } => {
                if workspace.focused_pane() != Some(source) {
                    return Err(Unavailable);
                }
                let change = require(workspace.resolve_pane_move(source, target))?;
                self.apply(Workspace, |app, _, cx| app.move_pane(&change, cx))
            }
            CloseBlock(block) => {
                if !active || !workspace.can_close_pane() {
                    return Err(Unavailable);
                }
                let pane = require(workspace.placed_block(block))?;
                self.close_panes_action(&[pane].into())
            }
            FocusPane(PaneTarget::Attached(id)) => self.apply(HandlerNotifies, |app, _, cx| {
                app.focus_attached_pane(id, cx);
            }),
            FocusPane(PaneTarget::View { host, pane }) => self.apply(Workspace, |app, w, cx| {
                app.focus_view_pane(host, pane, w, cx);
            }),
            FocusPane(PaneTarget::Activity { host, address }) => {
                self.apply(KeepPalette, |app, w, cx| {
                    app.open_activity_pane(host, address, w, cx);
                })
            }
            FocusPane(PaneTarget::Host(address)) => {
                self.apply(Workspace, |app, _, cx| app.focus_host_pane(address, cx))
            }
            ResizePane(edge, ratio) => self.resize_action(Adjustment::Edge(edge, ratio)),
            SetPaneLabel(id, ref label) => {
                ensure(connected && workspace.panes().contains_key(&id))?;
                self.apply(Workspace, |Desktop { workspace, .. }, _, _| {
                    workspace.set_pane_label(id, label.clone());
                })
            }
            Scroll(scroll) => self.scroll_action(scroll),
            ShowPaneActions => {
                require(workspace.focused_pane())?;
                self.show_page(Page::PaneActions(None))
            }
            CustomAction(ref name) => {
                ensure(!matches!(workspace.pane_target(), Some(Target::File(_))))?;
                self.apply(Workspace, |app, w, cx| {
                    app.custom_action(name.clone(), w, cx);
                })
            }
            AnswerPrompt(index) => {
                self.apply(KeepPalette, |app, w, cx| app.answer_prompt(index, w, cx))
            }
            AnswerServerUpdate(ref answer) => {
                let available = matches!(
                    app.overlay.palette.as_ref().map(|p| &p.page),
                    Some(Page::Answer(Confirmation::Restart(pending))) if answer.as_ref().is_none_or(|update| update == pending)
                );
                ensure(available)?;
                self.apply(Workspace, |_, _, cx| {
                    if let Some(update) = answer.clone() {
                        let task = cx.background_spawn(async move {
                            connection::this_computer().and_then(|host| Ok(update.restart(&host)?))
                        });
                        Desktop::on_ready(cx, task, |app, result, cx| {
                            if let Err(error) = result {
                                app.feedback
                                    .show(format!("Cannot restart the local server: {error}"), cx);
                            }
                        })
                        .detach();
                    }
                })
            }
            SidebarOption(choice) => self.apply(Workspace, |app, _, cx| {
                let Desktop {
                    machines, sidebar, ..
                } = app;
                machines.choose_sidebar_option(sidebar, choice, cx);
            }),

            BrowseDirectory(kind, ref path) => self.browse_directory(kind, path),
            PastePath(pane, ref path) => {
                ensure(workspace.focused_pane() == Some(pane))?;
                self.apply(Workspace, |app, _, cx| {
                    app.insert_host_path(pane, path.clone(), cx);
                })
            }
            CopyPath(ref path) => self.apply(Workspace, |Desktop { workspace, .. }, _, cx| {
                workspace.view().write_clipboard(path.clone(), cx);
            }),
            OpenPort(pane, port) => {
                ensure(native && workspace.focused_pane() == Some(pane))?;
                self.apply(Workspace, |app, _, cx| {
                    let Desktop {
                        feedback,
                        workspace,
                        ..
                    } = app;
                    workspace.open_service(feedback, port, cx);
                })
            }
            SaveHostFile(ref path) => {
                ensure(workspace.host().is_remote())?;
                self.apply(Workspace, |Desktop { workspace, .. }, _, cx| {
                    workspace.save_host_file(Arc::clone(path), cx);
                })
            }
            PreviewHostFile(ref path) => {
                let focused = workspace.focused_pane();
                ensure(native)?;
                self.apply(KeepPalette, |app, _, cx| {
                    app.preview_files(focused, PreviewRequest::Path(Arc::clone(path)), cx);
                })
            }
            ForwardPort(ref kind) => self.forward_port(kind),

            CopyHostKey => {
                let id = require(workspace.host().remote_client())?
                    .target_id()
                    .clone();
                self.apply(Workspace, |app, _, cx| {
                    let Desktop {
                        feedback,
                        workspace,
                        ..
                    } = app;
                    workspace.view().write_clipboard(id.to_string(), cx);
                    feedback.show("Host public key copied", cx);
                })
            }
            PairDevice => {
                ensure(workspace.can_manage_devices() && app.machines.access.pairing())?;
                self.apply(Workspace, |app, _, cx| app.share_machine(cx))
            }
            CopyInvitation => {
                ensure(workspace.can_manage_devices() && app.machines.access.pairing())?;
                self.apply(KeepPalette, |app, _, cx| {
                    let Desktop {
                        overlay, workspace, ..
                    } = app;
                    overlay.copy_invitation(workspace, cx);
                })
            }
            Devices => {
                ensure(workspace.can_manage_devices())?;
                self.apply(Workspace, |app, _, cx| app.paired_devices(None, cx))
            }
            ConfirmRevoke(ref id) => {
                ensure(workspace.can_manage_devices())?;
                self.show_page(Page::Answer(Confirmation::Revoke(id.clone())))
            }
            RevokeDevice(ref id) => {
                ensure(workspace.can_manage_devices())?;
                self.apply(Workspace, |app, _, cx| {
                    app.paired_devices(Some(id.clone()), cx);
                })
            }
            SubmitHostAddress => {
                let available = native
                    && app
                        .overlay
                        .palette
                        .as_ref()
                        .is_some_and(|p| app.machines.can_submit_host_address(p));
                ensure(available)?;
                self.apply(KeepPalette, |app, _, cx| {
                    let Desktop {
                        overlay, workspace, ..
                    } = app;
                    overlay.submit_host_address(workspace, cx);
                })
            }
            OpenSavedHost(ref id) => {
                ensure(native)?;
                let host = require(
                    app.overlay
                        .palette
                        .as_ref()
                        .and_then(|palette| palette.openable_host(id, &app.machines.access)),
                )?
                .clone();
                self.apply(KeepPalette, |app, w, cx| {
                    let Desktop {
                        input,
                        machines,
                        overlay,
                        workspace,
                        ..
                    } = app;
                    machines.open_saved_host(workspace, overlay, input, host, w, cx);
                })
            }
            RemoveSavedHost(ref id) => {
                ensure(native)?;
                let action = require(
                    app.overlay
                        .palette
                        .as_ref()
                        .and_then(|palette| palette.forget_action(id)),
                )?;
                self.apply(KeepPalette, |app, _, cx| {
                    saved::show(
                        app,
                        SavedPage::AfterForget {
                            action,
                            key: id.clone(),
                        },
                        cx,
                    );
                })
            }

            Guide(topic) => self.show_page(Page::GettingStarted(Onboarding::Topic(topic))),
            Setup(ref setup) => {
                let available = native && setup.available(app.overlay.palette.as_ref());
                ensure(available)?;
                self.apply(Workspace, |app, _, cx| app.run_setup(setup.clone(), cx))
            }
        }
    }

    pub(super) fn select_tab_action(self, target: WindowId) -> Result<(), Unavailable> {
        let selection = require(self.desktop().workspace.tab_selection(target))?;
        self.apply(Workspace, |app, _, cx| app.open_selected_tab(selection, cx))
    }

    pub(super) fn mark_tab_action(
        self,
        target: Option<WindowId>,
        mark: TabMark,
    ) -> Result<(), Unavailable> {
        let id = require(self.desktop().workspace.tab_to_mark(target, mark))?;
        self.apply(Workspace, |app, _, cx| app.workspace.mark_tab(id, mark, cx))
    }

    pub(super) fn close_tabs_action(self, tabs: &[WindowId]) -> Result<(), Unavailable> {
        let app = self.desktop();
        let close = require(CloseRequest::tabs(&app.workspace, &app.settings, tabs))?;
        self.try_apply(Workspace, |app, _, cx| app.request_close(close, cx))
    }

    pub(super) fn rename_tab_action(self, target: WindowId) -> Result<(), Unavailable> {
        require(self.desktop().workspace.catalog().live_window(target))?;
        self.show_page(Page::Entry(NameEntry::Tab(target)))
    }

    pub(super) fn move_to_tab_action(
        self,
        position: impl FnOnce(Option<usize>) -> Option<usize>,
    ) -> Result<(), Unavailable> {
        let app = self.desktop();
        let source = require(app.workspace.focused_pane())?;
        let target = require(app.workspace.listed_target(position))?;
        let change = require(app.workspace.resolve_pane_move(source, target))?;
        self.apply(Workspace, |app, _, cx| app.move_pane(&change, cx))
    }

    pub(super) fn resize_action(self, adjustment: Adjustment) -> Result<(), Unavailable> {
        ensure(self.desktop().workspace.can_resize_split())?;
        self.apply(Workspace, |app, w, cx| {
            app.rearrange_panes(w, |app| app.adjust_split(adjustment, w, cx));
        })
    }
}

impl WorkspaceView {
    pub(super) fn mark_tab(&self, id: WindowId, mark: TabMark, cx: &mut Context<Desktop>) {
        self.apply_tab_mark(&[id], mark);
        if matches!(mark, TabMark::Mute | TabMark::Unmute) {
            platform::refresh_badge(cx);
        }
    }
}

impl Desktop {
    fn run_setup(&mut self, setup: Setup, cx: &Context<Self>) {
        let mut progress = Palette::new(Page::GettingStarted(Onboarding::Loading));
        progress.notice = Some(setup.progress().into());
        let task = cx.background_spawn(async move { setup.run() });
        progress.load = Some(Self::on_ready(cx, task, |app, result, cx| {
            match result {
                Ok(Outcome::Review(review)) => app.overlay.open_palette(
                    &mut app.workspace,
                    &mut app.input,
                    Palette::new(Page::GettingStarted(Onboarding::Review(review))),
                ),
                Ok(Outcome::Installed(message)) => {
                    app.overlay
                        .dismiss_palette(&mut app.workspace, &mut app.input);
                    app.feedback.show(message, cx);
                }
                Err(error) => {
                    app.overlay
                        .dismiss_palette(&mut app.workspace, &mut app.input);
                    app.feedback
                        .show(format!("Cannot set up this computer. {error}"), cx);
                }
            }
            cx.notify();
        }));
        self.overlay
            .open_palette(&mut self.workspace, &mut self.input, progress);
    }
}

impl WorkspaceView {
    fn can_resize_split(&self) -> bool {
        if self
            .layout()
            .focused()
            .is_some_and(|id| self.file_panes().has_branch(id))
        {
            self.active_tab_in_scope()
        } else {
            self.focused_pane().is_some() && self.active_editor().is_some()
        }
    }

    fn has_session_destination(&self, session: Option<SessionId>) -> bool {
        self.catalog()
            .live_sessions()
            .is_some_and(|sessions| session.is_none_or(|id| sessions.iter().any(|s| s.id == id)))
    }
}

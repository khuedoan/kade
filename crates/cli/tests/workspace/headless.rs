//! A client with no desktop, CLI commands or server internals drives two real hosts.

use super::fixture::{Host as Server, private_runtime, wait_for};
use super::undo::set_undo_period;
use anyhow::{Context as _, Result, bail, ensure};
use kade_client::api::window_id;
use kade_client::host::{Change, Host};
use kade_client::hub::{Hub, Inbox};
use kade_client::session::demand::{Request, ViewTerminal};
use kade_client::session::structure::{
    self, Focus, LaunchDirectory, LaunchTarget, PaneClose, Rejection, Submission,
};
use kade_client::terminal::ScreenStatus;
use kade_client::terminal::viewer::{Event, InputSender, Message, ViewerPlan};
use kade_client::workspace::work::{Dispatch, Finished, Reply, Work};
use kade_client::workspace::{SessionSave, Workspace};
use kade_client::{PaneBinding, PaneId};
use kade_protocol::api::window::{
    LayoutEdit, SplitDirection, SplitRatio, SplitResize, TiledLayout,
};
use kade_protocol::terminal::{Claim, ControlState, Event as Record, Geometry, Input};
use kade_protocol::{ProcessRef, SessionId, WindowId};
use std::convert::Infallible;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tokio::task::spawn_blocking;
use tokio::time::{sleep, timeout};

const WAIT: Duration = Duration::from_secs(15);

struct Client {
    host: Host,
    hub: Hub,
    inbox: Inbox,
    state: Workspace,
    window: WindowId,
}

enum Target {
    Window(Option<SessionId>),
    Split(ProcessRef),
}

struct Screen {
    input: InputSender,
    events: mpsc::Receiver<Message>,
}

impl Client {
    async fn connect(server: &Server, window: WindowId) -> Result<Self> {
        let (mut hub, inbox) = Hub::new();
        let host = hub.connect(Host::directory(server.root())?);
        let mut client = Self {
            hub,
            inbox,
            host,
            state: Workspace::default(),
            window,
        };
        client.wait(Workspace::connected).await?;
        Ok(client)
    }

    async fn wait(&mut self, ready: impl Fn(&Workspace) -> bool + Send + Sync) -> Result<()> {
        timeout(WAIT, async {
            while !ready(&self.state) {
                let message = self.inbox.next().await.context("host feed stopped")?;
                let Some(update) = self.hub.receive(message) else {
                    continue;
                };
                match update.change {
                    Change::Connected(_) | Change::Workspace => {
                        let current = update.current.context("missing workspace")?;
                        self.state.update(&current.workspace);
                    }
                    Change::Disconnected => self.state.disconnect(),
                    Change::Connecting | Change::Activity | Change::Notice(_) => (),
                }
            }
            Ok(())
        })
        .await
        .context("no matching workspace revision")?
    }

    fn undo_work(&self) -> Result<Work> {
        let now = Instant::now();
        let offer = self.state.undo_offer(now).context("no Undo")?;
        self.state
            .undo_work(&self.host, &offer, now)
            .context("Undo changed")
    }

    async fn restore_editor(&mut self, editor: ProcessRef) -> Result<()> {
        let work = self.undo_work()?;
        let Some(Finished::Undone(result)) = self.state.finish(work.run(), Instant::now()) else {
            bail!("lost Undo");
        };
        result?;
        assert!(self.state.take_restored().is_none());
        self.wait(|s| s.process("editor") == Some(editor)).await?;
        let selection = self
            .state
            .take_restored()
            .context("no confirmed selection")??;
        assert_eq!(selection.windows[0].1, Some(editor.block));
        assert!(
            self.state
                .live()
                .unwrap()
                .version
                .observes(&selection.version)
        );
        Ok(())
    }

    fn attach(&self, pane: PaneId, name: String, plan: ViewerPlan) -> Result<Screen> {
        let (tx, events) = mpsc::sync_channel(16);
        let input = self
            .state
            .attach(&self.host, pane, name, plan, move |event| {
                tx.send(event).is_ok()
            })
            .context("viewer is stale or already attached")?;
        Ok(Screen { input, events })
    }

    async fn create_session(&mut self, name: &str) -> Result<SessionId> {
        let work = self
            .state
            .save_session_work(&self.host, SessionSave::Create(Some(name.into())))?;
        let expected = self.state.pending_session().context("missing save")?.id();
        let Some(Finished::SessionSaved(result)) = self.state.finish(work.run(), Instant::now())
        else {
            bail!("lost session save");
        };
        let id = result?.id;
        assert_eq!(id, expected);
        self.wait(|s| s.session_name(id) == Some(name)).await?;
        Ok(id)
    }

    async fn launch(&mut self, at: Target) -> Result<(ProcessRef, Screen)> {
        let (id, name, anchor, target) = match at {
            Target::Window(session) => (
                test_pane(1),
                format!("shell-{}", self.window),
                None,
                LaunchTarget::Window {
                    session: session.into(),
                    directory: LaunchDirectory::Default,
                },
            ),
            Target::Split(process) => (
                test_pane(2),
                "editor".to_owned(),
                Some(process),
                LaunchTarget::Split {
                    anchor: test_pane(1),
                    direction: SplitDirection::Right,
                    bounds: None,
                },
            ),
        };
        let launch = self.state.launch_pane(self.window, id, target)?;
        let Submission::Send(ready) = launch.submission else {
            bail!("launch queued in an idle window")
        };
        let screen = self.attach(id, name.clone(), ViewerPlan::Managed(launch.worker))?;
        ensure!(matches!(
            self.state
                .dispatch_structure(&self.host, ready, |_| Geometry::INITIAL, |_| anchor),
            Dispatch::Viewer
        ));
        let Message::Mutation(reply) = screen.events.recv_timeout(WAIT)? else {
            bail!("missing placement receipt before the first frame")
        };
        let Some(Finished::Structure(result)) = self.state.finish(reply, Instant::now()) else {
            bail!("lost launch");
        };
        let structure::Change::Registered {
            terminal: PaneBinding { pane, process },
            ..
        } = result.result?
        else {
            bail!("no process in launch reply")
        };
        assert_eq!(pane, id);
        self.wait(|s| s.process(&name) == Some(process)).await?;
        Ok((process, screen))
    }

    async fn execute(&mut self, change: Submission) -> Result<()> {
        let Submission::Send(ready) = change else {
            bail!("edit queued in an idle window")
        };
        let Dispatch::Worker(work) = self.state.dispatch_structure(
            &self.host,
            ready,
            |_| unreachable!(),
            |_| unreachable!(),
        ) else {
            bail!("edit waited for a launch")
        };
        let Some(Finished::Structure(edit)) = self.state.finish(work.run(), Instant::now()) else {
            bail!("lost edit");
        };
        edit.result?;
        let window = self.window;
        self.wait(|s| !s.pending_write(window)).await
    }

    async fn resize_and_focus(&mut self, shell: ProcessRef, editor: ProcessRef) -> Result<Focus> {
        let window = self.window;
        let resize = LayoutEdit::Split(SplitResize::Divider {
            first: shell,
            second: editor,
            ratio: SplitRatio::from_percent(65).unwrap(),
        });
        let edit = self.state.edit_layout(window, resize)?.submission;
        self.execute(edit).await?;
        let tab = self.state.tab(window).context("missing split")?;
        assert!(
            matches!(&tab.layout.tree, TiledLayout::Split { ratio, .. } if ratio.percent() == 65)
        );
        let focus = Focus::Block(shell);
        let change = self
            .state
            .select(window, focus)?
            .context("new split never took focus")?;
        self.execute(change).await?;
        assert_eq!(
            self.state.tab(window).unwrap().focus.focused_block_id,
            shell.block
        );

        Ok(focus)
    }

    fn editor(&self, process: ProcessRef) -> Result<Screen> {
        let plan = self
            .state
            .viewer_plan(
                ViewTerminal {
                    name: "editor",
                    process: Some(process),
                    status: &ScreenStatus::Dormant,
                },
                Request::Focus,
            )
            .context("editor no longer visible")?;
        self.attach(test_pane(2), "editor".into(), plan)
    }
}

impl Screen {
    fn shell_pid(&mut self) -> Result<u32> {
        self.input
            .try_send(Input::ClaimControl(Claim::Request, [1; 16]))?;
        let mut output = Vec::new();
        let deadline = Instant::now() + WAIT;
        while output.len() < 65536 {
            let message = self
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
            let Message::Pane(viewer, Event::Terminal { generation, event }) = message else {
                bail!("terminal stopped before sending its process ID")
            };
            ensure!(viewer.active_pane().is_some());
            match self.input.apply(generation, event, Ok::<_, Infallible>)? {
                Record::Control(ControlState::Controlling) => {
                    self.input
                        .try_send(Input::UserBytes(b"printf '\\001%s\\002' \"$$\"\r".to_vec()))?;
                }
                Record::InputRejected => bail!("host rejected input"),
                Record::Output(bytes) => {
                    output.extend(bytes);
                    if let Some((_, rest)) = String::from_utf8_lossy(&output).split_once('\x01')
                        && let Some((pid, _)) = rest.split_once('\x02')
                    {
                        return Ok(pid.parse()?);
                    }
                }
                _ => (),
            }
        }
        bail!("no process ID in the first 64 KiB")
    }
}

#[tokio::test]
async fn a_tab_edit_and_its_reply_belong_to_the_original_host_and_view() -> Result<()> {
    let server = Server::new();
    let window = window_id();
    let mut client = Client::connect(&server, window).await?;
    let (_, screen) = client.launch(Target::Window(None)).await?;
    let edit = || client.state.tab_title(window, Some("Build".into()));
    let another_client = Host::socket(client.host.workspace_socket().context("missing socket")?)?;
    assert!(matches!(
        client.state.catalog_work(&another_client, edit()?),
        Err(Rejection::HostChanged)
    ));

    let snapshot = client
        .hub
        .server(client.host.identity())
        .context("missing host")?
        .current()
        .context("missing snapshot")?;
    let mut other = Workspace::default();
    other.update(&snapshot.workspace);
    assert!(matches!(
        other.catalog_work(&client.host, edit()?),
        Err(Rejection::TabChanged)
    ));

    let work = client.state.catalog_work(&client.host, edit()?)?;
    assert!(other.finish(work.run(), Instant::now()).is_none());
    client
        .wait(|state| {
            state
                .tab(window)
                .is_some_and(|tab| tab.layout.name == "Build")
        })
        .await?;
    drop((screen, client));
    server.stop();
    Ok(())
}

#[tokio::test]
async fn split_focus_input_reconnect_and_undo_are_isolated_by_host() -> Result<()> {
    let window = window_id();
    let left = Server::new();
    let right = Server::new();
    let mut a = Client::connect(&left, window).await?;
    let mut b = Client::connect(&right, window).await?;
    let id = a.create_session("Development").await?;
    let mut selected = a
        .hub
        .subscribe(a.host.identity(), Some(id))
        .context("missing session")?;
    let idle = a.create_session("Idle").await?;
    let idle_feed = a
        .hub
        .subscribe(a.host.identity(), Some(idle))
        .context("missing idle session")?;
    let untouched = idle_feed.current().context("missing idle structure")?;
    let (shell, _) = a.launch(Target::Window(Some(id))).await?;
    let (other, _) = b.launch(Target::Window(None)).await?;
    assert_ne!(shell.boot, other.boot);
    let (editor, mut screen) = a.launch(Target::Split(shell)).await?;
    let (independent, mut other_screen) = b.launch(Target::Split(other)).await?;
    assert!(timeout(WAIT, selected.changed()).await?);
    let session = selected.current().context("missing structure")?;
    assert_eq!(session.active_window(), Some(window));
    assert!(session.blocks().get(shell.block).is_some());
    assert!(session.blocks().get(editor.block).is_some());
    assert!(Arc::ptr_eq(
        &untouched,
        &idle_feed.current().context("lost idle session")?
    ));
    let pid = screen.shell_pid()?;
    let other_pid = other_screen.shell_pid()?;
    assert_ne!(pid, other_pid);
    drop((screen, other_screen));

    let focus = a.resize_and_focus(shell, editor).await?;
    a.state.disconnect();
    assert!(matches!(
        a.state.select(window, focus),
        Err(Rejection::Disconnected)
    ));
    a.hub.disconnect(a.host.identity());
    assert!(selected.current().is_none());
    a.host = a.hub.connect(a.host);
    a.wait(Workspace::connected).await?;
    let restored = a
        .hub
        .subscribe(a.host.identity(), Some(id))
        .context("missing restored session")?;
    assert_eq!(
        restored
            .current()
            .context("missing restored structure")?
            .active_window(),
        Some(window)
    );
    assert_eq!(a.editor(editor)?.shell_pid()?, pid);

    let close = vec![PaneClose {
        process: editor,
        title: "Editor".into(),
    }];
    let edit = a.state.close_panes(window, close)?;
    a.execute(edit).await?;
    a.wait(|s| s.undo_label(Instant::now()).is_some()).await?;
    assert!(a.state.process("editor").is_none());
    assert!(
        restored
            .current()
            .context("missing closed structure")?
            .blocks()
            .get(editor.block)
            .is_none()
    );
    assert_eq!(
        a.state.undo_label(Instant::now()).as_deref(),
        Some("Editor")
    );
    assert!(b.state.undo_label(Instant::now()).is_none());
    assert_eq!(b.editor(independent)?.shell_pid()?, other_pid);

    a.restore_editor(editor).await?;
    assert!(
        restored
            .current()
            .context("missing restored structure")?
            .blocks()
            .get(editor.block)
            .is_some()
    );
    assert_eq!(a.editor(editor)?.shell_pid()?, pid);
    drop((a, b));
    left.stop();
    right.stop();
    Ok(())
}

#[tokio::test]
async fn a_tab_close_cannot_take_an_unreviewed_split() -> Result<()> {
    let server = Server::new();
    let window = window_id();
    let mut owner = Client::connect(&server, window).await?;
    let (shell, _shell_screen) = owner.launch(Target::Window(None)).await?;
    let mut reviewer = Client::connect(&server, window).await?;
    reviewer.wait(|s| s.tab(window).is_some()).await?;
    let prepare = |client: &Client| -> Result<Work> {
        let tab = client.state.review_tab(window, Some(shell))?;
        let request = client.state.close_tabs(window, vec![tab], "Tab".into())?;
        Ok(client.state.close_work(&client.host, request)?)
    };
    let pending = prepare(&reviewer)?;
    let (editor, _editor_screen) = owner.launch(Target::Split(shell)).await?;
    let split = server.version();
    let Some(Finished::Closed(result)) = reviewer.state.finish(pending.run(), Instant::now())
    else {
        bail!("lost close response");
    };
    assert!(result.is_err(), "close took a new pane without review");
    assert_eq!(server.version(), split);
    reviewer
        .wait(|s| s.process("editor") == Some(editor))
        .await?;
    assert_eq!(
        reviewer.state.tab(window).unwrap().layout.blocks,
        [shell.block, editor.block]
    );
    assert!(reviewer.state.undo_label(Instant::now()).is_none());

    let confirmed = prepare(&reviewer)?;
    let sibling = window_id();
    let mut other = Client::connect(&server, sibling).await?;
    let (survivor, _other_screen) = other.launch(Target::Window(None)).await?;
    let Some(Finished::Closed(result)) = reviewer.state.finish(confirmed.run(), Instant::now())
    else {
        bail!("lost confirmed close response");
    };
    result?;
    owner.wait(|s| s.tab(window).is_none()).await?;
    assert_eq!(
        owner.state.tab(sibling).unwrap().layout.blocks,
        [survivor.block]
    );
    drop((owner, reviewer, other));
    server.stop();
    Ok(())
}

#[tokio::test]
async fn close_and_undo_an_empty_session_from_a_headless_view() -> Result<()> {
    let server = Server::new();
    let mut client = Client::connect(&server, window_id()).await?;
    let id = client.create_session("Work").await?;
    let another_host = Host::directory(server.root())?;
    assert!(matches!(
        client
            .state
            .save_session_work(&another_host, SessionSave::Rename(id, "Other".into())),
        Err(Rejection::HostChanged)
    ));
    assert!(client.state.pending_session().is_none());

    let request = client.state.close_session(id, None)?;
    let work = client.state.close_work(&client.host, request)?;
    let Some(Finished::Closed(result)) = client.state.finish(work.run(), Instant::now()) else {
        bail!("lost session close");
    };
    assert!(result?.expires_in.is_some());
    client
        .wait(|state| state.session_name(id).is_none())
        .await?;
    assert!(matches!(
        client
            .state
            .save_session_work(&client.host, SessionSave::Rename(id, "Other".into())),
        Err(Rejection::SessionClosed)
    ));
    assert_eq!(
        client.state.undo_label(Instant::now()).as_deref(),
        Some("Work")
    );

    let work = client.undo_work()?;
    let Some(Finished::Undone(result)) = client.state.finish(work.run(), Instant::now()) else {
        bail!("lost session Undo");
    };
    result?;
    client
        .wait(|state| state.session_name(id) == Some("Work"))
        .await?;
    let restored = client
        .state
        .take_restored()
        .context("missing restored session")??;
    assert_eq!(restored.session, Some(id));
    assert_eq!(restored.windows, []);
    Ok(())
}

async fn close_during_slow_save(server: &Server, work: Work) -> Result<Reply> {
    use rusqlite::{Connection, ErrorCode};

    let before = server.version();
    let path = server.path("kade/resume.sqlite3");
    let reader = Connection::open(&path)?;
    let probe = Connection::open(&path)?;
    probe.busy_timeout(Duration::ZERO)?;
    reader.execute_batch("BEGIN; SELECT snapshot FROM workspaces;")?;
    let reply = spawn_blocking(move || work.run());
    wait_for("close waiting for its durable save", || {
        match probe.execute_batch("BEGIN IMMEDIATE") {
            Ok(()) => {
                probe.execute_batch("ROLLBACK").unwrap();
                None
            }
            Err(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => Some(()),
            Err(error) => panic!("cannot check the close save: {error}"),
        }
    });
    assert_eq!(server.version(), before);
    sleep(Duration::from_millis(1_250)).await;
    reader.execute_batch("ROLLBACK")?;
    Ok(reply.await?)
}

#[tokio::test]
async fn a_slow_close_save_leaves_undo_available() -> Result<()> {
    #[derive(Clone, Copy)]
    enum Selection {
        Session,
        Tabs,
        Panes,
    }

    let runtime = private_runtime();
    set_undo_period(runtime.path(), 1);
    let server = Server::with_storage(runtime, true);
    let window = window_id();
    let mut client = Client::connect(&server, window).await?;
    let id = client.create_session("Work").await?;
    let (shell, _screen) = client.launch(Target::Window(None)).await?;
    for (selection, name) in [
        (Selection::Session, "Work"),
        (Selection::Tabs, "Tab"),
        (Selection::Panes, "Editor"),
    ] {
        let work = match selection {
            Selection::Session => {
                let request = client.state.close_session(id, None)?;
                client.state.close_work(&client.host, request)?
            }
            Selection::Tabs => {
                let tab = client.state.review_tab(window, Some(shell))?;
                let request = client.state.close_tabs(window, vec![tab], name.into())?;
                client.state.close_work(&client.host, request)?
            }
            Selection::Panes => {
                let (editor, _screen) = client.launch(Target::Split(shell)).await?;
                let submission = client.state.close_panes(
                    window,
                    vec![PaneClose {
                        process: editor,
                        title: name.into(),
                    }],
                )?;
                let Submission::Send(ready) = submission else {
                    bail!("close queued in an idle window");
                };
                let Dispatch::Worker(work) = client.state.dispatch_structure(
                    &client.host,
                    ready,
                    |_| unreachable!(),
                    |_| unreachable!(),
                ) else {
                    bail!("close waited for a launch");
                };
                work
            }
        };
        let is_visible = |state: &Workspace| match selection {
            Selection::Session => state.session_name(id).is_some(),
            Selection::Tabs => state.tab(window).is_some(),
            Selection::Panes => state.process("editor").is_some(),
        };
        assert!(is_visible(&client.state));
        let reply = close_during_slow_save(&server, work).await?;
        let closed = match client.state.finish(reply, Instant::now()) {
            Some(Finished::Closed(result)) => result?,
            Some(Finished::Structure(edit)) => {
                let structure::Change::Closed(closed) = edit.result? else {
                    bail!("missing pane close");
                };
                closed
            }
            _ => bail!("lost close"),
        };
        client.wait(|state| !is_visible(state)).await?;
        assert!(
            closed.expires_in.is_some(),
            "save used up the Undo period for {name}"
        );
        assert_eq!(
            client.state.undo_label(Instant::now()).as_deref(),
            Some(name)
        );
        let work = client.undo_work()?;
        let Some(Finished::Undone(result)) = client.state.finish(work.run(), Instant::now()) else {
            bail!("lost Undo");
        };
        result?;
        client.wait(is_visible).await?;
        let restored = client.state.take_restored().context("missing restore")??;
        if matches!(selection, Selection::Session) {
            assert_eq!(restored.session, Some(id));
        } else {
            assert_eq!(restored.windows[0].0.id, window);
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_hub_shares_one_subscription_and_removes_only_the_closed_host() -> Result<()> {
    let first = Server::new();
    let second = Server::new();
    let (mut hub, inbox) = Hub::new();
    let a = hub.connect(Host::directory(first.root())?);
    let b = hub.connect(Host::directory(second.root())?);
    timeout(WAIT, async {
        while [a.identity(), b.identity()]
            .iter()
            .any(|id| hub.server(id).and_then(|s| s.current()).is_none())
        {
            let message = inbox.next().await.context("host feed stopped")?;
            let _published = hub.receive(message);
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    let before = |hub: &Hub, host: &Host| {
        Arc::clone(
            &hub.server(host.identity())
                .unwrap()
                .current()
                .unwrap()
                .workspace,
        )
    };
    let mut feed = hub
        .subscribe(a.identity(), None)
        .context("ungrouped windows")?;
    assert!(feed.current().is_some());
    let first_snapshot = before(&hub, &a);
    let second_snapshot = before(&hub, &b);
    let again = hub.connect(Host::directory(first.root())?);
    assert!(Arc::ptr_eq(&first_snapshot, &before(&hub, &again)));
    hub.disconnect(a.identity());
    assert!(hub.server(a.identity()).is_none());
    assert!(!timeout(WAIT, feed.changed()).await?);
    assert!(feed.current().is_none());
    assert!(Arc::ptr_eq(&second_snapshot, &before(&hub, &b)));
    drop(hub);
    first.stop();
    second.stop();
    Ok(())
}

#[tokio::test]
async fn transferring_a_viewed_window_keeps_one_attachment_per_view() -> Result<()> {
    let server = Server::new();
    let window = window_id();
    let mut client = Client::connect(&server, window).await?;
    let from = client.create_session("Source").await?;
    let to = client.create_session("Destination").await?;
    let source = client
        .hub
        .subscribe(client.host.identity(), Some(from))
        .context("source feed")?;
    let destination = client
        .hub
        .subscribe(client.host.identity(), Some(to))
        .context("destination feed")?;
    let (process, mut screen) = client.launch(Target::Window(Some(from))).await?;
    let name = format!("shell-{window}");
    let plan = |view: &Workspace| {
        view.viewer_plan(
            ViewTerminal {
                name: &name,
                process: Some(process),
                status: &ScreenStatus::Dormant,
            },
            Request::Focus,
        )
        .context("missing viewer plan")
    };

    let transfer = client
        .state
        .assign_tabs(vec![window], Some(to), Some(window))?;
    let work = client.state.catalog_work(&client.host, transfer)?;
    let Some(Finished::Catalog(result)) = client.state.finish(work.run(), Instant::now()) else {
        bail!("lost tab transfer");
    };
    result?;
    client
        .wait(|state| state.tab(window).is_some_and(|tab| tab.session == Some(to)))
        .await?;
    assert!(
        source
            .current()
            .unwrap()
            .blocks()
            .get(process.block)
            .is_none()
    );
    assert!(
        destination
            .current()
            .unwrap()
            .blocks()
            .get(process.block)
            .is_some()
    );
    assert!(client.state.take_session_change(Some(window)));
    assert!(
        client
            .state
            .attach(
                &client.host,
                test_pane(99),
                name.clone(),
                plan(&client.state)?,
                |_| { panic!("the duplicate viewer opened a stream") }
            )
            .is_none()
    );

    let mut another = Workspace::default();
    another.update(
        &client
            .hub
            .server(client.host.identity())
            .unwrap()
            .current()
            .unwrap()
            .workspace,
    );
    let input = another
        .attach(
            &client.host,
            test_pane(1),
            name.clone(),
            plan(&another)?,
            |_| true,
        )
        .context("one view consumed another view's attachment demand")?;
    assert_eq!(input.viewer().active_pane(), Some(test_pane(1)));
    drop(input);
    assert!(screen.shell_pid()? > 0);

    drop((screen, client));
    server.stop();
    Ok(())
}

#[tokio::test]
async fn a_restart_retires_old_input_before_reopening_the_confirmed_block() -> Result<()> {
    let server = Server::persistent();
    let window = window_id();
    let mut client = Client::connect(&server, window).await?;
    let (before, mut screen) = client.launch(Target::Window(None)).await?;
    let name = format!("shell-{window}");
    assert!(screen.shell_pid()? > 0);
    let old_viewer = screen.input.viewer();

    let server = server.restart();
    client
        .wait(|state| {
            state
                .process(&name)
                .is_some_and(|process| process.boot != before.boot)
        })
        .await?;
    let after = client.state.process(&name).context("restored process")?;
    assert_eq!(before.block, after.block);
    assert!(old_viewer.active_pane().is_none());
    assert!(
        screen
            .input
            .try_send(Input::UserBytes(b"stale input".to_vec()))
            .is_err()
    );

    let plan = client
        .state
        .viewer_plan(
            ViewTerminal {
                name: &name,
                process: Some(before),
                status: &ScreenStatus::Disconnected,
            },
            Request::Resume,
        )
        .context("confirmed block did not resume")?;
    assert_eq!(plan.process(), Some(after));
    let mut recovered = client.attach(test_pane(1), name, plan)?;
    assert!(
        recovered
            .input
            .try_send(Input::UserBytes(b"early input".to_vec()))
            .is_err()
    );
    assert!(recovered.shell_pid()? > 0);

    drop((screen, recovered, client));
    server.stop();
    Ok(())
}

fn test_pane(number: usize) -> PaneId {
    kade_client::PaneIds::new()
        .nth(number - 1)
        .expect("pane fixture ID")
}

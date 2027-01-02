use crate::actions;
use crate::actions::{Command, ForwardAction, Page, Palette, PaletteItems, Service};
use crate::components::feedback::Feedback;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::window::{Desktop, update_if_alive};
use crate::workspace::WorkspaceView;
use anyhow::{Context as _, Result, bail, ensure};
use gpui::{App, ClipboardItem, Context, Task};
use kade_client::PaneId;
use kade_client::forwarding::TcpForward;
use kade_client::workspace::Workspace;
use kade_protocol::tunnel::Target;
use kade_protocol::{BlockId, SessionId};
use std::collections::BTreeMap;
use std::num::NonZeroU16;
use std::time::Duration;

pub(super) type Forwards = BTreeMap<Target, Forward>;

pub(super) struct Forward {
    tunnel: TcpForward,
    expiry: Option<Task<()>>,

    title: String,
    address: String,
    session: Option<SessionId>,
    block: Option<BlockId>,
}

impl Forward {
    pub(super) const fn automatic(&self) -> bool {
        self.expiry.is_some()
    }

    fn abandoned(&self, catalog: &Workspace) -> bool {
        !self.tunnel.listening()
            || (self.automatic()
                && !self.tunnel.in_use()
                && self
                    .block
                    .is_some_and(|id| !catalog.terminals().any(|pane| pane.process.block == id)))
    }

    fn state(&self) -> &'static str {
        if !self.tunnel.listening() {
            "Stopped"
        } else if self.tunnel.in_use() {
            "In use"
        } else {
            "Listening"
        }
    }
}

impl Overlay {
    pub(crate) fn discover_services(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        pane: PaneId,
        cx: &Context<Desktop>,
    ) {
        use gpui::AppContext as _;

        let Some(process) = workspace.panes().get(&pane).and_then(|pane| pane.process) else {
            return;
        };
        let host = workspace.host().clone();
        let mut picker = Palette::new(Page::Services {
            pane,
            entries: Vec::new(),
        });
        picker.notice = Some("Looking for services in this pane…".into());

        let loading = cx.background_spawn(async move { host.listeners(process) });

        picker.load = Some(Desktop::on_ready(cx, loading, |app, result, cx| {
            let Some(Palette {
                page: Page::Services { entries, .. },
                load,
                notice,
                ..
            }) = app.overlay.palette.as_mut()
            else {
                return;
            };

            *load = None;
            *notice = match result {
                Ok(services) => {
                    *entries = services
                        .into_iter()
                        .map(|listener| Service {
                            port: listener.port,
                            label: format!("http://127.0.0.1:{}", listener.port),
                            owner: format!("{} · PID {}", listener.process, listener.pid),
                        })
                        .collect();
                    entries
                        .is_empty()
                        .then(|| "No TCP services in this pane.".into())
                }
                Err(error) => Some(format!("Cannot list services. {error}")),
            };
            cx.notify();
        }));

        self.open_palette(workspace, input, picker);
    }
}

impl WorkspaceView {
    pub(crate) fn open_service(
        &self,
        feedback: &mut Feedback,
        port: NonZeroU16,
        cx: &mut Context<Desktop>,
    ) {
        let local = if self.host().is_remote() {
            self.forward_browser_port(port, false, cx)
        } else {
            Ok(port.get())
        };

        match local {
            Ok(port) => cx.open_url(&format!("http://127.0.0.1:{port}/")),
            Err(error) => feedback.show(error.to_string(), cx),
        }
    }

    pub(crate) fn stop_automatic_forwards(&self, cx: &mut App) {
        if let Some(feed) = self.feed()
            && feed.read(cx).forwards.values().any(Forward::automatic)
        {
            feed.update(cx, |host, cx| {
                host.forwards.retain(|_, forward| !forward.automatic());
                cx.notify();
            });
        }
    }

    fn new_forward(&self, tunnel: TcpForward, target: &str) -> Forward {
        let pane = self.focused_pane();
        let address = tunnel.address().to_string();
        let mut title = format!("{address} → {target}");
        if let Some(label) = pane.and_then(|id| self.pane_automatic_label(&self.panes()[&id])) {
            title.push_str(" · ");
            title.push_str(label);
        }

        Forward {
            title,
            address,
            session: self.current_session(),
            block: pane
                .and_then(|id| self.panes()[&id].process)
                .map(|process| process.block),
            tunnel,
            expiry: None,
        }
    }

    pub(crate) fn forward_browser_port(
        &self,
        port: NonZeroU16,
        fixed: bool,
        cx: &mut Context<Desktop>,
    ) -> Result<u16> {
        let Some(client) = self.host().remote_client() else {
            bail!("Remote loopback forwarding requires Iroh");
        };

        let feed = self.feed().context("No active host")?;
        let target = Target::Tcp(port);
        feed.update(cx, |host, cx| {
            let forwards = &mut host.forwards;
            forwards.retain(|_, forward| forward.tunnel.listening());

            let forward = if let Some(forward) = forwards.get_mut(&target) {
                let local = forward.tunnel.address().port();
                ensure!(
                    !fixed || local == port.get(),
                    "Stop the existing forward before starting the OAuth callback"
                );
                if !forward.automatic() {
                    return Ok(local);
                }
                forward
            } else {
                ensure!(
                    forwards.values().filter(|item| item.automatic()).count() < 8,
                    "Too many automatic port forwards"
                );
                let tunnel = client.forward(&target, if fixed { port.get() } else { 0 })?;
                let forward = self.new_forward(tunnel, &format!("Host port {port} (automatic)"));
                forwards.entry(target.clone()).or_insert(forward)
            };

            let lifetime = Duration::from_secs(if fixed { 300 } else { 3600 });
            let timer = cx.background_executor().timer(lifetime);
            forward.expiry = Some(cx.spawn(async move |host, cx| {
                timer.await;
                update_if_alive(&host, cx, |host, cx| {
                    host.forwards.remove(&target);
                    cx.notify();
                });
            }));
            cx.notify();
            Ok(forward.tunnel.address().port())
        })
    }

    pub(crate) fn list_forwards<'a>(
        &'a self,
        session: Option<SessionId>,
        query: &str,
        cx: &'a App,
    ) -> PaletteItems<'a> {
        let Some(feed) = self.feed() else {
            return Vec::new();
        };
        feed.read(cx)
            .forwards
            .iter()
            .filter(|(_, item)| {
                session.is_none_or(|id| item.session == Some(id))
                    && actions::matches_query(query, [&item.title, item.state()])
            })
            .map(|(target, item)| {
                (
                    Command::ForwardPort(ForwardAction::Inspect(target.clone())),
                    item.title.as_str(),
                    item.state(),
                )
            })
            .collect()
    }

    pub(crate) fn forward_items<'a>(
        &'a self,
        target: Option<&Target>,
        query: &str,
        cx: &'a App,
    ) -> PaletteItems<'a> {
        let Some(feed) = self.feed() else {
            return Vec::new();
        };
        let forwards = &feed.read(cx).forwards;
        if let Some(target) = target.filter(|target| forwards.contains_key(*target)) {
            return vec![
                (
                    Command::ForwardPort(ForwardAction::Copy(target.clone())),
                    "Copy local address",
                    forwards[target].address.as_str(),
                ),
                (
                    Command::ForwardPort(ForwardAction::Stop(target.clone())),
                    "Stop forwarding",
                    "",
                ),
            ];
        }

        let mut items = self.list_forwards(None, &query.to_lowercase(), cx);
        if let Ok(target) = query.parse::<Target>() {
            if let Some(forward) = forwards.get(&target) {
                return vec![(
                    Command::ForwardPort(ForwardAction::Inspect(target)),
                    forward.title.as_str(),
                    forward.state(),
                )];
            }

            let label = match target {
                Target::Tcp(_) => "Forward host port",
                Target::Socket(_) => "Forward host socket",
            };
            items.insert(
                0,
                (
                    Command::ForwardPort(ForwardAction::Start(target)),
                    label,
                    "Enter",
                ),
            );
        }

        if !query.is_empty() {
            return items;
        }

        if let Some(id) = self.current_session()
            && let Some(name) = self.catalog().session_name(id)
            && forwards.values().any(|item| item.session == Some(id))
        {
            items.push((
                Command::ForwardPort(ForwardAction::Session(id)),
                "Show session forwards",
                name,
            ));
        }

        if forwards.values().any(|item| item.abandoned(self.catalog())) {
            items.push((
                Command::ForwardPort(ForwardAction::StopAbandoned),
                "Remove abandoned forwards",
                "",
            ));
        }

        items
    }
}

impl Overlay {
    pub(crate) fn forward_action(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        action: ForwardAction,
        cx: &mut Context<Desktop>,
    ) {
        let (Some(client), Some(feed)) = (workspace.host().remote_client(), workspace.feed())
        else {
            return;
        };

        let mut palette = Palette {
            page: Page::PortForwards(None),
            ..Palette::default()
        };

        match action {
            ForwardAction::Open => (),
            ForwardAction::Session(id) => palette.page = Page::SessionForwards(id),
            ForwardAction::StopAbandoned => {
                feed.update(cx, |host, cx| {
                    host.forwards
                        .retain(|_, item| !item.abandoned(workspace.catalog()));
                    cx.notify();
                });
            }
            ForwardAction::Start(target)
                if feed
                    .read(cx)
                    .forwards
                    .get(&target)
                    .is_some_and(|forward| forward.tunnel.listening()) =>
            {
                palette.page = Page::PortForwards(Some(target));
            }
            ForwardAction::Start(target) => match client.forward(&target, 0) {
                Ok(tunnel) => {
                    let title = match &target {
                        Target::Tcp(port) => format!("Host port {port}"),
                        Target::Socket(name) => format!("Host socket {name}"),
                    };

                    let forward = workspace.new_forward(tunnel, &title);
                    feed.update(cx, |host, cx| {
                        host.forwards.insert(target.clone(), forward);
                        cx.notify();
                    });
                    palette.page = Page::PortForwards(Some(target));
                }
                Err(error) => palette.notice = Some(format!("Cannot open a local port. {error}")),
            },
            ForwardAction::Inspect(target) => {
                palette.page = Page::PortForwards(Some(target));
            }
            ForwardAction::Copy(target) => {
                if let Some(forward) = feed.read(cx).forwards.get(&target) {
                    cx.write_clipboard(
                        gpui::ClipboardKind::Standard,
                        ClipboardItem::new_string(forward.address.clone()),
                    );
                }
                return;
            }
            ForwardAction::Stop(target) => {
                feed.update(cx, |host, cx| {
                    host.forwards.remove(&target);
                    cx.notify();
                });
            }
        }

        self.open_palette(workspace, input, palette);
    }
}

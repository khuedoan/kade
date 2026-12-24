use super::network::Route;
use crate::workspace::WorkspaceView;
use gpui::{App, GpuSpecs, SharedString, Window};
use kade_client::host::{ActivityFeed, ServerEngine};
use kade_client::terminal::ScreenStatus;
use kade_client::workspace::Workspace;
use kade_protocol::api::catalog::CatalogVersion;
use std::fmt::Write as _;

#[derive(PartialEq)]
pub(super) struct Snapshot {
    host: HostStatus,
    route: Route,
    catalog: CatalogStatus,
    activity: Option<ActivityFeed>,
    pending_tabs: usize,
    terminal: Option<TerminalStatus>,
    pub(super) graphics: Graphics,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HostStatus {
    Online,
    Connecting,
    Reconnecting,
    WaitingToConnect,
    WaitingToRetry,
    AccessDenied,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CatalogStatus {
    None,
    Cached,
    Current,
    Behind(u64),
    DifferentRun,
    Ahead,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TerminalStatus {
    Dormant,
    Waiting,
    Live,
    Busy,
    Disconnected,
    Closed,
}

impl Snapshot {
    pub(super) fn read(view: &WorkspaceView, graphics: Graphics, cx: &App) -> Self {
        let catalog = view.catalog();
        let server = view.feed().and_then(|feed| feed.read(cx).server(cx));
        let shared = server.and_then(ServerEngine::current);

        let host = if view.host().access_denied() {
            HostStatus::AccessDenied
        } else if shared.is_some() || (server.is_none() && catalog.connected()) {
            HostStatus::Online
        } else {
            match (
                server.map(ServerEngine::connecting),
                catalog.workspace().is_some(),
            ) {
                (Some(true), false) => HostStatus::Connecting,
                (Some(true), true) => HostStatus::Reconnecting,
                (Some(false), false) => HostStatus::WaitingToConnect,
                (Some(false), true) => HostStatus::WaitingToRetry,
                (None, _) => HostStatus::Unavailable,
            }
        };

        let route = view
            .host()
            .remote_client()
            .map_or(Route::Local, |client| Route::from(client.selected_path()));

        Self {
            host,
            route,
            catalog: CatalogStatus::read(
                catalog,
                shared.map(|snapshot| snapshot.workspace.catalog.version),
            ),
            activity: (host == HostStatus::Online).then(|| view.host_activity().feed()),
            pending_tabs: catalog.pending_tabs(),
            terminal: view
                .focused_pane()
                .and_then(|id| view.panes().get(&id))
                .map(|pane| TerminalStatus::from(&pane.status)),
            graphics,
        }
    }

    pub(super) fn connection(&self) -> [(&'static str, SharedString); 2] {
        [
            ("Host status", self.host.label().into()),
            ("Connection path", self.route.label().into()),
        ]
    }

    pub(super) fn sync(&self) -> [(&'static str, SharedString); 4] {
        let activity = match self.activity {
            Some(ActivityFeed::Live) => "Live",
            Some(ActivityFeed::Waiting) => "Waiting for first report",
            Some(ActivityFeed::Unavailable) => "Unavailable",
            None => "Offline",
        };
        [
            ("Workspace view", self.catalog.label()),
            (
                "Tabs with pending edits",
                self.pending_tabs.to_string().into(),
            ),
            ("Program activity", activity.into()),
            (
                "Focused terminal",
                self.terminal.map_or("None", TerminalStatus::label).into(),
            ),
        ]
    }

    pub(super) fn redacted_report(&self) -> String {
        let mut report = String::from("Kade diagnostics\n");
        for (label, value) in self
            .connection()
            .into_iter()
            .chain(self.sync())
            .chain(self.graphics.safe_rows())
        {
            writeln!(report, "{label}: {value}").expect("write to string");
        }
        report
    }
}

impl HostStatus {
    const fn label(self) -> &'static str {
        match self {
            Self::Online => "Online",
            Self::Connecting => "Connecting",
            Self::Reconnecting => "Reconnecting",
            Self::WaitingToConnect => "Waiting to connect",
            Self::WaitingToRetry => "Waiting to retry",
            Self::AccessDenied => "Access denied",
            Self::Unavailable => "Unavailable",
        }
    }
}

impl CatalogStatus {
    fn read(view: &Workspace, latest: Option<CatalogVersion>) -> Self {
        let Some(visible) = view.workspace().map(|view| view.catalog.version) else {
            return Self::None;
        };
        if !view.connected() {
            return Self::Cached;
        }

        match latest {
            Some(latest) if latest.epoch != visible.epoch => Self::DifferentRun,
            Some(latest) if latest.revision > visible.revision => {
                Self::Behind(latest.revision - visible.revision)
            }
            Some(latest) if latest.revision < visible.revision => Self::Ahead,
            _ => Self::Current,
        }
    }

    fn label(self) -> SharedString {
        match self {
            Self::None => "Waiting for first catalog".into(),
            Self::Cached => "Cached view".into(),
            Self::Current => "Current".into(),
            Self::Behind(lag) => format!("{lag} revisions behind host feed").into(),
            Self::DifferentRun => "Host restarted, view pending".into(),
            Self::Ahead => "Ahead of host feed".into(),
        }
    }
}

impl From<&ScreenStatus> for TerminalStatus {
    fn from(value: &ScreenStatus) -> Self {
        match value {
            ScreenStatus::Dormant => Self::Dormant,
            ScreenStatus::Connecting => Self::Waiting,
            ScreenStatus::Live => Self::Live,
            ScreenStatus::Backpressure => Self::Busy,
            ScreenStatus::Disconnected => Self::Disconnected,
            ScreenStatus::Closed(_) => Self::Closed,
        }
    }
}

impl TerminalStatus {
    const fn label(self) -> &'static str {
        match self {
            Self::Dormant => "Not attached",
            Self::Waiting => "Waiting for screen",
            Self::Live => "Live",
            Self::Busy => "Input queue full",
            Self::Disconnected => "Disconnected",
            Self::Closed => "Closed",
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Graphics {
    renderer: Option<&'static str>,
    scale: f32,
    adapter: Option<Adapter>,
}

#[derive(Clone, PartialEq, Eq)]
struct Adapter {
    software: bool,
    name: SharedString,
    driver: SharedString,
    version: SharedString,
}

impl From<GpuSpecs> for Adapter {
    fn from(spec: GpuSpecs) -> Self {
        Self {
            software: spec.is_software_emulated,
            name: spec.device_name.into(),
            driver: spec.driver_name.into(),
            version: spec.driver_info.into(),
        }
    }
}

impl Graphics {
    pub(super) fn read(w: &Window, native: bool) -> Self {
        let adapter = w.gpu_specs().map(Adapter::from);
        let renderer = if native && cfg!(target_os = "macos") {
            Some("Metal")
        } else if cfg!(target_os = "linux") && adapter.is_some() {
            Some("wgpu")
        } else {
            None
        };
        Self {
            renderer,
            adapter,
            scale: w.scale_factor(),
        }
    }

    fn safe_rows(&self) -> [(&'static str, SharedString); 3] {
        let emulation = self.adapter.as_ref().map_or("Not reported", |adapter| {
            if adapter.software { "Yes" } else { "No" }
        });
        [
            ("Renderer", self.renderer.unwrap_or("Not reported").into()),
            ("Display scale", format!("{}×", self.scale).into()),
            ("Software emulation", emulation.into()),
        ]
    }

    pub(super) fn rows(&self) -> impl Iterator<Item = (&'static str, SharedString)> + '_ {
        let adapter = self.adapter.as_ref();
        let device = adapter
            .filter(|adapter| !adapter.name.is_empty())
            .map_or_else(|| "Not reported".into(), |adapter| adapter.name.clone());
        let driver = adapter
            .filter(|adapter| !adapter.driver.is_empty())
            .map(|adapter| ("Driver", adapter.driver.clone()));
        let details = adapter
            .filter(|adapter| !adapter.version.is_empty())
            .map(|adapter| ("Driver details", adapter.version.clone()));

        self.safe_rows()
            .into_iter()
            .chain([("Device", device)])
            .chain(driver)
            .chain(details)
    }
}

#[cfg(test)]
mod tests {
    use super::{Adapter, CatalogStatus, Graphics, HostStatus, Route, Snapshot, TerminalStatus};

    #[test]
    fn redacted_report_omits_device_and_driver_text() {
        let snapshot = Snapshot {
            host: HostStatus::Reconnecting,
            route: Route::Relayed,
            catalog: CatalogStatus::Behind(2),
            activity: None,
            pending_tabs: 3,
            terminal: Some(TerminalStatus::Closed),
            graphics: Graphics {
                renderer: Some("wgpu"),
                scale: 2.,
                adapter: Some(Adapter {
                    software: true,
                    name: "Private device name".into(),
                    driver: "/private/example".into(),
                    version: "token=SECRET".into(),
                }),
            },
        };
        let expected = "Kade diagnostics\n\
            Host status: Reconnecting\n\
            Connection path: Relayed\n\
            Workspace view: 2 revisions behind host feed\n\
            Tabs with pending edits: 3\n\
            Program activity: Offline\n\
            Focused terminal: Closed\n\
            Renderer: wgpu\n\
            Display scale: 2×\n\
            Software emulation: Yes\n";
        assert_eq!(snapshot.redacted_report(), expected);
        assert!(
            snapshot
                .graphics
                .rows()
                .any(|(_, value)| value == "token=SECRET")
        );
    }
}

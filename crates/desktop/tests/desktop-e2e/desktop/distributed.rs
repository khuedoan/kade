//! Two clients use independent device keys, processes and routes to the same hosts.

mod selection;

use super::Rig;
use crate::fixture::{self, Process};
use crate::mesh::{self, Network, Route};
use anyhow::{Context as _, Result, ensure};
use kade_client::api::request_id;
use kade_protocol::SessionId;
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::window::WindowView;
use serde_json::{Value, json};
use std::fs;

struct Device<'a> {
    rig: &'a Rig,
    network: Option<&'a Network>,
    address: &'a str,
}

impl Device<'_> {
    fn peer(&self, args: &[&str]) -> Result<Value> {
        let bin = fixture::bin("kade")?;
        let mut command = match self.network {
            Some(net) => net.command(&self.rig.display.env, &bin),
            None => self.rig.display.cmd(bin),
        };
        command.arg("peer").args(args);
        let bytes = fixture::feed(&mut command, self.address.as_bytes())?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    fn api(&self, request: &Value) -> Result<Value> {
        self.peer(&["api", "request", &request.to_string()])
            .with_context(|| format!("Run {}", request["op"]))
    }

    fn shared(&self, request: &Value) -> Result<Value> {
        self.peer(&["shared", &request.to_string()])
    }

    fn launch(&self, target: &Value) -> Result<Value> {
        self.api(&json!({"op":"window.launch","request_id":request_id(),"target":target}))
    }

    fn catalog(&self) -> Result<WorkspaceSnapshot> {
        let snapshot: WorkspaceSnapshot = serde_json::from_value(self.peer(&["api", "catalog"])?)?;
        snapshot.validate()?;
        Ok(snapshot)
    }

    fn windows(&self, id: SessionId) -> Result<Vec<WindowView>> {
        let snapshot = self.catalog()?;
        Ok(snapshot
            .windows
            .into_iter()
            .filter(|entry| entry.session == Some(id))
            .collect())
    }

    fn record(&self, terminal: &str, shell: &str, name: &str) -> Result<String> {
        let path = self.rig.path(name);
        let text = format!("{shell} > {}\r", fixture::shell_path(&path));
        let process = self
            .catalog()?
            .catalog
            .process(terminal)
            .context("missing terminal")?;
        self.api(&json!({"op":"block.event","process":process,"event":{"text":text}}))?;
        fixture::until(name, || Ok(path.metadata().is_ok_and(|m| m.len() > 0)))?;
        Ok(fs::read_to_string(path)?.trim().to_owned())
    }
}

fn publish(route: &Route, host: &Rig, clients: &[&Rig]) -> Result<(Process, String)> {
    let mut command = route.publisher(host, clients)?;
    mesh::start_address(command.args(["--direct-only", "--port", "49153"]))
}

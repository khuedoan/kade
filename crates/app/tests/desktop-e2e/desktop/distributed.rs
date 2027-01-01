//! Two clients use independent device keys, processes and routes to the same hosts.

mod history;
mod selection;
mod windows;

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

fn directory(desk: &Device<'_>, laptop: &Device<'_>, forge: &Device<'_>) -> Result<()> {
    let id = fixture::text(
        forge
            .rig
            .display
            .cmd(fixture::bin("kade")?)
            .env("KADE_IDENTITY_FILE", forge.rig.path("host.key"))
            .args(["peer", "id"]),
    )?;
    let id = id.trim();
    let entry = json!({"id":id, "name":"Build box", "route":forge.address});
    let mut save = entry.clone();
    save["edit"] = json!("save");
    let reply = desk.shared(&json!({"op":"edit_hosts","edits":[save]}))?;
    ensure!(reply["result"] == "saved");
    ensure!(laptop.shared(&json!({"op":"hosts"}))?["value"] == json!([entry]));
    laptop.shared(&json!({"op":"edit_hosts","edits":[{"edit":"forget","id":id}]}))?;
    ensure!(desk.shared(&json!({"op":"hosts"}))?["value"] == json!([]));
    ensure!(forge.catalog()?.catalog.host_name.as_deref() == Some("forge"));
    Ok(())
}

#[test]
#[ignore = "requires four private network stacks"]
fn iroh_workspace() -> Result<()> {
    let studio = Route::direct()?;
    let network = studio.second_client()?;
    let forge = Route::second_host(&network)?;
    let mut first = Rig::with_test_renderer()?;
    let mut second = Rig::with_test_renderer()?;
    fixture::set(&mut first.display.env, "KADE_RESUME", "1");
    first.start_named_host(Some(&studio), "studio")?;
    second.start_named_host(Some(&forge), "forge")?;
    let (mut publisher, address) = publish(&studio, &first, &[&first, &second])?;
    let (_forge_publisher, other) = publish(&forge, &second, &[&first, &second])?;
    let desk = Device {
        rig: &first,
        network: None,
        address: &address,
    };
    let laptop = Device {
        rig: &second,
        network: Some(&network),
        address: &address,
    };
    let other_desk = Device {
        rig: &first,
        network: None,
        address: &other,
    };
    let other_laptop = Device {
        address: &other,
        ..laptop
    };
    for (client, host) in [
        (&desk, "studio"),
        (&laptop, "studio"),
        (&other_desk, "forge"),
        (&other_laptop, "forge"),
    ] {
        ensure!(client.catalog()?.catalog.host_name.as_deref() == Some(host));
    }
    directory(&desk, &laptop, &other_laptop)?;
    history::check(&desk, &laptop)?;
    let restored = windows::check(&desk, &laptop, &other_desk)?;
    let old = desk.catalog()?.catalog.version.epoch;

    publisher.stop()?;
    first.host.take().context("missing workspace")?.stop()?;
    first.start_named_host(Some(&studio), "studio")?;
    let (_restarted, address) = publish(&studio, &first, &[&first, &second])?;
    let desk = Device {
        rig: &first,
        network: None,
        address: &address,
    };
    let laptop = Device {
        address: &address,
        ..laptop
    };
    let snapshot = laptop.catalog()?;
    ensure!(snapshot.catalog.version.epoch != old);
    ensure!(desk.windows(restored.session.context("missing session")?)? == [restored]);
    ensure!(
        snapshot
            .catalog
            .terminals
            .iter()
            .any(|p| p.name == "logs" && p.label.as_deref() == Some("Logs"))
    );
    ensure!(desk.record("logs", "pwd", "recovered")? == "/tmp");
    Ok(())
}

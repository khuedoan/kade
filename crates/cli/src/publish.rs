//! Publish only the services that the operator enables.

mod confirm;

use anyhow::{Context as _, Result, ensure};
use clap::Args;
use kade_paths::transfer::CopyIssue;
use kade_protocol::tunnel::{Bind, Destination, SocketName};
use kade_server::publisher::{
    Devices, EndpointGrants, InvitationMode, Publisher, Services, UploadGrantSource, WriteGrant,
    WriteGrants,
};
use kade_transport::iroh::listener::Network;
use kade_transport::iroh::{EndpointId, runtime};
use std::collections::HashMap;
use std::io::{self, Write as _};
use std::num::NonZeroU16;
use std::path::PathBuf;

#[derive(Args)]
struct Access {
    /// Allow this device for the lifetime of this publisher. Repeat for more devices.
    #[arg(long, value_name = "CLIENT_ID")]
    allow: Vec<EndpointId>,
    /// Load and track the host's paired devices.
    #[arg(long)]
    paired: bool,
    /// Confirm one invitation with a code.
    #[arg(long, conflicts_with = "pair_qr")]
    pair_confirm: bool,
    /// Show a QR code for a single-use invitation.
    #[arg(long)]
    pair_qr: bool,
}

#[derive(Args, Default, Eq, PartialEq)]
pub(crate) struct UploadDirectories {
    /// Allow named uploads into a directory only this account can write to.
    /// Unix also accepts sticky temporary directories owned by this account or the system.
    /// Use an absolute path. Repeat for more directories.
    #[arg(long = "write-dir", value_name = "DIR")]
    directories: Vec<PathBuf>,
    /// Allow named uploads in this owned directory and its owned subdirectories.
    #[arg(long = "write-tree", value_name = "DIR")]
    trees: Vec<PathBuf>,
    /// Also accept owned paths writable by one of this account's groups in this tree.
    #[arg(long = "write-group-tree", value_name = "DIR")]
    group_trees: Vec<PathBuf>,
}

impl UploadDirectories {
    pub(crate) fn open(self) -> io::Result<WriteGrants> {
        let grants = self.directories.into_iter().map(WriteGrant::Directory);
        let grants = grants
            .chain(self.trees.into_iter().map(WriteGrant::Tree))
            .chain(self.group_trees.into_iter().map(WriteGrant::GroupTree));
        WriteGrants::serve(grants, |path, error| {
            let choice = match CopyIssue::find(error) {
                Some(CopyIssue::GroupWritable) => {
                    " Use --write-group-tree to approve group writes."
                }
                Some(CopyIssue::LinkedParent) => " Use the real directory path for the grant.",
                _ => "",
            };
            eprintln!(
                "Upload folder {} is unavailable. {error}.{choice} Kade will check it again on upload.",
                path.display()
            );
        })
    }
}

#[derive(Args)]
pub(super) struct Serve {
    #[command(flatten)]
    access: Access,
    /// Publish a workspace in this directory.
    #[arg(long, value_name = "DIR")]
    session_dir: Option<PathBuf>,
    #[command(flatten)]
    writes: UploadDirectories,
    /// Print the connection address as a QR code.
    #[arg(long)]
    qr: bool,
    /// Bind a specific UDP port.
    #[arg(long, value_name = "UDP_PORT")]
    port: Option<NonZeroU16>,
    /// Allow connections to this loopback TCP port.
    #[arg(long, value_name = "TCP_PORT")]
    forward: Vec<NonZeroU16>,
    /// Expose a named Unix socket.
    #[arg(long, value_parser = socket_binding, value_name = "NAME=PATH")]
    forward_socket: Vec<(SocketName, PathBuf)>,
    /// Allow clients to listen on this loopback TCP port.
    #[arg(long, value_name = "TCP_PORT")]
    reverse_port: Vec<NonZeroU16>,
    /// Allow clients to listen on this named socket.
    #[arg(long, value_name = "NAME")]
    reverse_socket: Vec<SocketName>,
    /// Allow clients to connect to this exact host address or Unix socket path.
    #[arg(long, value_name = "HOST:PORT|PATH")]
    forward_endpoint: Vec<Destination>,
    /// Allow clients to listen at this exact host address or Unix socket path.
    #[arg(long, value_name = "IP:PORT|PATH")]
    reverse_listen: Vec<Bind>,
    /// Accept a client's forwarded SSH agent.
    #[arg(long)]
    ssh_agent: bool,
    /// Disable relays and public discovery.
    #[arg(long, conflicts_with = "relay_url")]
    direct_only: bool,
    /// Use only this relay.
    #[arg(long, value_name = "URL")]
    relay_url: Option<String>,
}

fn socket_binding(binding: &str) -> Result<(SocketName, PathBuf)> {
    use std::os::unix::net::SocketAddr;

    let (name, path) = binding
        .split_once('=')
        .context("Use a socket name and path")?;
    let name = name.parse()?;
    let path = PathBuf::from(path);
    ensure!(path.is_absolute(), "Use an absolute Unix socket path");
    SocketAddr::from_pathname(&path).context("Invalid Unix socket path")?;

    Ok((name, path))
}

impl Serve {
    pub(super) fn run(self) -> Result<()> {
        let invitation = if self.access.pair_confirm {
            Some(InvitationMode::Confirm)
        } else if self.access.pair_qr {
            Some(InvitationMode::Automatic)
        } else {
            None
        };
        let devices = Devices {
            allowed: self.access.allow.into_iter().collect(),
            paired: self.access.paired,
            invitation,
        };
        let network = match self.relay_url {
            Some(url) => Network::via_relay(&url)?,
            None if self.direct_only => Network::DIRECT_ONLY,
            None => Network::DEFAULT,
        };
        let sockets = {
            let mut sockets = HashMap::new();
            for (name, path) in self.forward_socket {
                ensure!(
                    sockets.insert(name, path).is_none(),
                    "Duplicate socket name"
                );
            }
            sockets
        };
        let workspace = self
            .session_dir
            .or_else(kade_paths::workspace_dir)
            .context("Cannot find the private workspace directory. Pass --session-dir.")?;
        runtime()?.block_on(async {
            let services = Services {
                workspace,
                forward: self.forward.into_iter().collect(),
                sockets,
                reverse: self.reverse_port.into_iter().collect(),
                reverse_sockets: self.reverse_socket.into_iter().collect(),
                endpoints: EndpointGrants::try_new(self.forward_endpoint, self.reverse_listen)
                    .await?,
                writes: self.writes.open()?,
                upload_grant_source: UploadGrantSource::Manual,
                ssh_agent: self.ssh_agent,
            };
            let mut publisher = Publisher::bind(services, devices, network, self.port).await?;
            let address = publisher.address();
            writeln!(io::stdout().lock(), "{address}")?;
            if self.qr || invitation == Some(InvitationMode::Automatic) {
                print_qr(address, invitation);
            }
            confirm::start(&mut publisher);
            publisher.serve().await;
            Ok(())
        })
    }
}

pub(crate) fn print_qr(address: &str, invitation: Option<InvitationMode>) {
    use qrcode::render::unicode::Dense1x2;
    use qrcode::{EcLevel, QrCode};

    let Ok(code) = QrCode::with_error_correction_level(address.as_bytes(), EcLevel::L) else {
        eprintln!("Too large for a QR code. Paste the address into Kade.");
        return;
    };

    match invitation {
        Some(InvitationMode::Confirm) => {
            eprintln!("Read this invitation with kade peer pair on the client.");
        }
        Some(InvitationMode::Automatic) => {
            eprintln!("Scan or paste this invitation to pair one device within five minutes.");
        }
        None => eprintln!("Scan this QR code in Kade."),
    }

    for line in code.render::<Dense1x2>().build().lines() {
        eprintln!("\x1b[38;2;0;0;0;48;2;255;255;255m{line}\x1b[0m");
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Result;
    use std::path::Path;

    #[test]
    fn only_the_first_equals_sign_separates_a_socket_name_from_its_path() -> Result<()> {
        let (name, path) = super::socket_binding("build=/tmp/a=b c")?;
        assert_eq!(name.to_string(), "build");
        assert_eq!(path, Path::new("/tmp/a=b c"));

        for binding in ["build", "build=", "build=relative", "a/b=/tmp/path"] {
            assert!(super::socket_binding(binding).is_err(), "{binding}");
        }
        super::socket_binding(&format!("build=/{}", "a".repeat(256))).unwrap_err();

        Ok(())
    }
}

//! Publish a workspace, pair devices and manage connections.

mod bootstrap;
mod uploads;

use crate::api::Api;
use crate::cli::Destination;
use crate::publish::{Serve, UploadDirectories};
use crate::tunnel::{self, Tunnel};
use anyhow::{Context as _, Result, ensure};
use clap::Subcommand;
use kade_client::connection::{Client, ClientPool};
use kade_client::pairing;
use kade_server::publisher;
use kade_transport::iroh::identity::device_id;
use kade_transport::iroh::listener::Network;
use kade_transport::iroh::{EndpointId, address};
use std::io;
use std::num::NonZeroU16;

/// Pair devices and forward connections.
#[derive(Subcommand)]
pub(super) enum Peer {
    /// Print this device's public key.
    Id,
    /// Read one invitation from standard input and print the host key.
    Pair,
    #[command(flatten)]
    Forward(Tunnel),
    /// Read the host key from standard input and use its workspace API.
    #[command(subcommand)]
    Api(Api),
    /// Send a shared-host request using the host key on standard input.
    Shared { request_json: String },
    /// Create a single-use invitation.
    Invite,
    /// Authorize a device over an existing SSH connection.
    Bootstrap { device_id: EndpointId },
    #[command(hide = true)]
    Publisher {
        #[arg(long)]
        #[cfg_attr(target_os = "linux", arg(conflicts_with = "service_port"))]
        direct_only: bool,
        #[cfg_attr(target_os = "linux", arg(long))]
        #[cfg_attr(not(target_os = "linux"), arg(skip))]
        service_port: Option<NonZeroU16>,
        #[cfg_attr(target_os = "linux", command(flatten))]
        #[cfg_attr(not(target_os = "linux"), arg(skip))]
        writes: UploadDirectories,
    },
    /// Publish the workspace for authorized devices.
    Serve(Box<Serve>),
    /// List paired devices.
    Devices,
    /// Remove a device's access to this host.
    Revoke { client_id: EndpointId },
    /// Manage upload directories for invitations and desktop SSH connections.
    #[command(subcommand)]
    Uploads(uploads::Uploads),
}

pub(super) fn run(command: Peer) -> Result<()> {
    let pool = ClientPool::default();
    let result = dispatch(&pool, command);
    pool.close();
    result
}

fn dispatch(pool: &ClientPool, command: Peer) -> Result<()> {
    match command {
        Peer::Id => println!("{}", device_id()?),
        Peer::Pair => {
            let key = pairing::pair(&address::read_ticket(io::stdin().lock())?, |code| {
                eprintln!("Pairing code {code}. Ask the host owner to compare it.");
            })?;
            println!("{key}");
        }
        Peer::Forward(tunnel) => return tunnel::run(pool, tunnel),
        Peer::Api(action) => return action.run(|| Ok(Destination::remote(read_client(pool)?))),
        Peer::Shared { request_json } => {
            let request =
                serde_json::from_str(&request_json).context("Invalid shared API request")?;
            let response = read_client(pool)?.shared(&request)?;
            println!("{}", serde_json::to_string(&response)?);
        }
        Peer::Invite => return bootstrap::invite(),
        Peer::Bootstrap { device_id } => return bootstrap::run(device_id),
        Peer::Publisher {
            direct_only,
            service_port,
            writes,
        } => {
            ensure!(
                service_port.is_some() || writes == UploadDirectories::default(),
                "Specify --service-port with publisher write directories"
            );
            let mode = match service_port {
                Some(port) => publisher::bootstrap::Mode::Managed {
                    port,
                    writes: writes.open()?,
                },
                None => publisher::bootstrap::Mode::Local(if direct_only {
                    Network::DIRECT_ONLY
                } else {
                    Network::DEFAULT
                }),
            };
            return bootstrap::serve(mode);
        }
        Peer::Serve(options) => return options.run(),
        Peer::Devices => {
            for device in publisher::paired_devices()? {
                println!("{device}");
            }
        }
        Peer::Revoke { client_id } => ensure!(
            publisher::revoke_device(client_id)?,
            "No paired device uses that ID"
        ),
        Peer::Uploads(command) => return command.run(),
    }
    Ok(())
}

pub(super) fn read_client(pool: &ClientPool) -> Result<Client> {
    Ok(pool.client(&address::read_ticket(io::stdin().lock())?)?)
}

//! Parse the endpoints before reading the host address from stdin.

use super::peer;
use anyhow::{Context as _, Result};
use clap::Subcommand;
use kade_client::connection::ClientPool;
use kade_protocol::tunnel::{SocketName, Target};
use kade_transport::iroh::runtime;
use std::fmt::Display;
use std::num::NonZeroU16;
use std::path::{self, PathBuf};
use std::sync::Arc;
use std::{env, io};

#[derive(Subcommand)]
pub(super) enum Tunnel {
    /// Forward a local listener to a host port or named socket.
    Forward {
        #[arg(value_name = "HOST_PORT_OR_SOCKET_NAME")]
        target: Target,
        local_port: Option<u16>,
        #[arg(long, value_name = "PATH", conflicts_with = "local_port")]
        listen_socket: Option<PathBuf>,
    },
    /// Forward a host port to a local port.
    Reverse {
        host_port: NonZeroU16,
        local_port: NonZeroU16,
    },
    /// Forward a named host socket to a local socket.
    ReverseSocket {
        host_name: SocketName,
        local_socket: PathBuf,
    },
    /// Offer your local SSH agent to the host.
    ForwardAgent,
}

pub(super) fn run(pool: &ClientPool, tunnel: Tunnel) -> Result<()> {
    let client = Arc::new(peer::read_client(pool)?);
    runtime()?.block_on(async {
        let stop = super::stop_signal()?;
        let (forward, address) = match tunnel {
            Tunnel::Forward {
                target,
                local_port,
                listen_socket,
            } => {
                if let Some(socket) = listen_socket {
                    let path = path::absolute(socket)?;
                    let forward = client.forward_unix(&target, &path)?;
                    return Ok(forward.wait_until(announce(path.display(), stop)).await?);
                }
                let forward = client.forward(&target, local_port.unwrap_or_default())?;
                let address = forward.address();
                return Ok(forward.wait_until(announce(address, stop)).await?);
            }
            Tunnel::Reverse {
                host_port: remote,
                local_port: local,
            } => (
                client.reverse_tcp(remote, local).await?,
                format!("Host 127.0.0.1:{remote}"),
            ),
            Tunnel::ReverseSocket {
                host_name: name,
                local_socket: path,
            } => {
                let address = format!("Host workspace socket reverse-{name}.sock");
                (client.reverse_socket(name, path).await?, address)
            }
            Tunnel::ForwardAgent => {
                let socket =
                    env::var_os("SSH_AUTH_SOCK").context("Start a local SSH agent first")?;
                (
                    client.forward_ssh_agent(socket.into()).await?,
                    "SSH agent forwarded".to_owned(),
                )
            }
        };

        Ok(forward.wait_until(announce(address, stop)).await?)
    })
}

async fn announce(
    address: impl Display,
    stop: impl Future<Output = ()>,
) -> kade_client::Result<()> {
    use std::io::Write as _;

    {
        let mut output = io::stdout().lock();
        writeln!(output, "{address}")?;
        output.flush()?;
    }

    stop.await;
    Ok(())
}

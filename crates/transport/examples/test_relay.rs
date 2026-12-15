//! Run an isolated HTTP relay for the network integration test. Production relays use HTTPS.

use anyhow::Result;
use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use std::net::SocketAddr;
use std::{env, io};
use tokio::signal;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    use anyhow::Context as _;
    use std::io::Write as _;

    let address: SocketAddr = env::args()
        .nth(1)
        .context("Supply a test network bind address")?
        .parse()?;

    let mut config = ServerConfig::default();
    config.relay = Some(RelayConfig::new(address));
    let relay = Server::spawn(config).await?;

    println!(
        "http://{}",
        relay.http_addr().context("Missing relay listener")?
    );
    io::stdout().flush()?;

    signal::ctrl_c().await?;
    Ok(())
}

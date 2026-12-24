//! The native desktop entry point is shared by Linux and macOS.

use std::{env, io};
use tracing::{Level, subscriber};
use tracing_subscriber::filter::{Targets, filter_fn};
use tracing_subscriber::fmt;
use tracing_subscriber::layer::SubscriberExt as _;

fn main() -> anyhow::Result<()> {
    let targets = env::var("RUST_LOG")
        .ok()
        .and_then(|value| value.parse::<Targets>().ok())
        .unwrap_or_else(|| Targets::new().with_default(Level::WARN));
    let output = fmt::layer()
        .compact()
        .with_ansi(false)
        .with_writer(io::stderr);
    subscriber::set_global_default(
        tracing_subscriber::registry()
            .with(filter_fn(|metadata| metadata.target().starts_with("kade")))
            .with(targets)
            .with(output),
    )?;
    kade_desktop::run()
}

//! Exercise a native Kade window with real GPUI input and in-memory terminal replies.
//! Use the measurement command to set an isolated home and enable the trace.

#![cfg_attr(
    target_os = "macos",
    expect(
        clippy::future_not_send,
        reason = "GPUI dispatch and the NSView must stay on the main thread"
    )
)]

#[cfg(target_os = "macos")]
mod session;
#[cfg(target_os = "macos")]
mod workload;

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("The Metal presentation test requires macOS.");
}

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    session::run()
}

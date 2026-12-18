//! A headless viewer uses the same queue and driver as a window.

use super::Server;
use anyhow::{Result, bail, ensure};
use kade_client::PaneId;
use kade_client::block::Priority;
use kade_client::host::Host;
use kade_client::terminal::viewer::{self, Event};
use kade_protocol::terminal::{Address, Event as Update, Input};
use std::convert::Infallible;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn a_headless_viewer_delivers_typeahead_to_the_first_screen_and_observes_exit() -> Result<()> {
    let (mut input, driver) = viewer::channel(test_pane(1));
    let command = b"KADE_PROBE=ready; echo headless-$KADE_PROBE\r".as_slice();
    input.try_send(Input::UserBytes(command.into()))?;
    assert!(input.pending_input());
    assert!(input.process().is_none());

    let server = Server::start()?;
    let host = Host::directory(server.socket.parent().expect("workspace directory"))?;
    let (send, events) = mpsc::channel();
    let reader = thread::spawn(move || {
        driver.connect(&host, "main", Address::Lookup, Priority::User, |event| {
            send.send(event).is_ok()
        });
    });

    let deadline = Instant::now() + Duration::from_secs(15);
    let left = || deadline.saturating_duration_since(Instant::now());
    let mut output = Vec::new();
    let mut exiting = false;
    loop {
        match events.recv_timeout(left())? {
            Event::Terminal { generation, event } => {
                assert_eq!(generation, 1);
                let event = input.apply(generation, event, Ok::<_, Infallible>)?;
                if let Update::Output(bytes) = event
                    && !exiting
                {
                    assert!(input.process().is_some());
                    output.extend(bytes);
                    let expected = b"headless-ready";
                    if output.windows(expected.len()).any(|w| w == expected) {
                        input.try_send(Input::UserBytes(b"exit\r".to_vec()))?;
                        exiting = true;
                    }
                }
            }
            Event::Exited => break,
            Event::Closed(error) => return Err(error.into()),
            Event::LaunchFailed(_) | Event::Reconnecting | Event::Disconnected(_) => {
                bail!("lost workspace shell")
            }
        }
    }
    ensure!(exiting, "The shell exited without running the command");
    reader.join().expect("terminal reader");
    Ok(())
}

fn test_pane(number: usize) -> PaneId {
    kade_client::PaneIds::new()
        .nth(number - 1)
        .expect("pane fixture ID")
}

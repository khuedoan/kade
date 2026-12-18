//! Stream controller status and release an interactive claim on stdin EOF.

use super::Destination;
use anyhow::Result;
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::terminal::{
    Address, AttachMode, CONTROL_STATE, CONTROL_STATUS, CONTROL_WATCH, Claim, ControlState, Input,
};
use kade_protocol::{ErrorCode, Rejection, frame};
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{io, thread};
use uuid::Uuid;

pub(super) fn follow(
    destination: &Destination,
    pane: &TerminalBinding,
    initial: Option<Claim>,
) -> Result<()> {
    use anyhow::Context as _;
    use std::io::Write as _;

    let request = Address::Bound(pane.process).open(AttachMode::Watch, &pane.name);
    let stream = destination.host().bind_terminal(request)?;
    let mut reader = stream.read;
    let mut writer = stream.write;
    let closing = Arc::new(AtomicBool::new(false));
    let _watch_writer = if let Some(claim) = initial {
        let key = *Uuid::new_v4().as_bytes();
        Input::ClaimControl(claim, key).write(&mut writer)?;

        let closing = Arc::clone(&closing);
        thread::spawn(move || read_claims(writer, key, &closing));
        None
    } else {
        frame::write_frame(&mut writer, CONTROL_WATCH, &[])?;
        Some(writer)
    };

    let mut stdout = io::stdout().lock();

    loop {
        let (kind, data) = match frame::read_frame(&mut reader) {
            Err(error)
                if closing.load(Ordering::Acquire)
                    && error.kind() == io::ErrorKind::UnexpectedEof =>
            {
                return Ok(());
            }
            frame => frame.context("Lost the pane control connection")?,
        };

        match (kind, data.as_slice()) {
            (CONTROL_STATUS, record) if initial.is_none() => {
                stdout.write_all(record)?;
                stdout.write_all(b"\n")?;
                stdout.flush()?;
            }
            (CONTROL_STATE, [state]) if initial.is_some() => {
                serde_json::to_writer(&mut stdout, &ControlState::decode(*state)?)?;
                stdout.write_all(b"\n")?;
                stdout.flush()?;
            }
            (b'x', []) => return Ok(()),
            (b'e', body) => {
                let error = Rejection::decode(body)?;
                if closing.load(Ordering::Acquire) && error.code == ErrorCode::AttachmentClosed {
                    return Ok(());
                }
                return Err(error.into());
            }
            _ => (),
        }
    }
}

fn read_claims(mut writer: impl Write, key: [u8; 16], closing: &AtomicBool) {
    use std::io::BufRead as _;

    for line in io::stdin().lock().lines() {
        let claim = match line.as_deref().map(str::trim) {
            Ok("request") => Claim::Request,
            Ok("take") => Claim::Take,
            Ok("release") => Claim::Release,
            Ok("") => continue,
            Ok(_) => {
                eprintln!("Enter request, take, or release");
                continue;
            }
            Err(_) => break,
        };

        if Input::ClaimControl(claim, key).write(&mut writer).is_err() {
            return;
        }
    }

    closing.store(true, Ordering::Release);
    let released = Input::ClaimControl(Claim::Release, key).write(&mut writer);
    drop(writer);

    if let Err(error) = released
        && !matches!(
            error.kind(),
            io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected
        )
    {
        tracing::warn!(kind = ?error.kind(), "Cannot release pane control");
    }
}

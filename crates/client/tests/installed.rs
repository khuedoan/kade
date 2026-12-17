//! Connect independent viewers to the workspace installed by the NixOS module.

use anyhow::{Context as _, Result, bail, ensure};
use kade_client::host::Host;
use kade_client::terminal::Opening;
use kade_protocol::api::block::TerminalInfo;
use kade_protocol::api::request::{ApiRequest, TerminalRequest};
use kade_protocol::terminal::{Address, AttachMode, Claim, ControlState, Decoder, Event, Input};
use kade_protocol::{ProcessRef, frame};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, thread};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Viewer {
    stream: UnixStream,
    decoder: Decoder,
}

impl Viewer {
    fn open(socket: &Path, target: Address, mode: AttachMode) -> Result<(Self, ProcessRef)> {
        let mut stream = UnixStream::connect(socket)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        let process = Opening::bind(&mut stream, target.open(mode, "main"))?;
        Ok((
            Self {
                stream,
                decoder: Decoder::default(),
            },
            process,
        ))
    }

    fn event(&mut self, deadline: Instant) -> Result<Event> {
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            ensure!(!left.is_zero(), "timed out waiting for a terminal event");
            self.stream.set_read_timeout(Some(left))?;
            let (op, bytes) = frame::read_frame(&mut self.stream)?;
            match self.decoder.receive(op, bytes)? {
                Some(Event::Exited) => bail!("the shell exited"),
                Some(event) => return Ok(event),
                None => {}
            }
        }
    }

    fn shell_pid(&mut self) -> Result<u32> {
        Input::Bytes(b"printf '\\001%s\\002' \"$$\"\r".to_vec()).write(&mut self.stream)?;
        let mut output = Vec::new();
        let deadline = Instant::now() + TIMEOUT;
        while output.len() < 65536 {
            if let Event::Output(bytes) = self.event(deadline)? {
                output.extend(bytes);
                if let Some((_, rest)) = String::from_utf8_lossy(&output).split_once('\x01')
                    && let Some((pid, _)) = rest.split_once('\x02')
                {
                    return Ok(pid.parse()?);
                }
            }
        }
        bail!("no shell PID in the first 64 KiB of output")
    }

    fn wait_control(&mut self, expected: ControlState) -> Result<()> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Event::Control(state) = self
                .event(deadline)
                .with_context(|| format!("waiting for {expected:?}"))?
                && state == expected
            {
                return Ok(());
            }
        }
    }
}

fn wait_viewers(host: &Host, process: ProcessRef, expected: usize) -> Result<()> {
    let start = Instant::now();
    loop {
        let terminals: Vec<TerminalInfo> = host
            .workspace_request(&ApiRequest::Terminal(TerminalRequest::List))?
            .one(b'm')?;
        let main = terminals
            .iter()
            .find(|t| t.terminal.name == "main")
            .context("missing main terminal")?;
        assert_eq!(
            main.terminal.process, process,
            "the workspace replaced main"
        );
        if main.attachments == expected {
            return Ok(());
        }
        ensure!(start.elapsed() < TIMEOUT, "viewers did not detach");
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
#[ignore = "run against an isolated packaged workspace with KADE_SOCKET"]
fn reattach_and_restore_control() -> Result<()> {
    use ControlState::{Controlling, Waiting};

    let socket = PathBuf::from(env::var_os("KADE_SOCKET").context("missing test socket")?);
    let host = Host::directory(socket.parent().context("missing workspace directory")?)?;
    let (mut first, process) = Viewer::open(&socket, Address::Lookup, AttachMode::Plain)?;
    let pid = first.shell_pid()?;
    drop(first);
    wait_viewers(&host, process, 0)?;

    let (mut second, _) = Viewer::open(&socket, Address::Bound(process), AttachMode::Plain)?;
    assert_eq!(second.shell_pid()?, pid, "the shell changed after reattach");
    drop(second);
    wait_viewers(&host, process, 0)?;

    let claim = |key, operation, state| -> Result<Viewer> {
        let (mut viewer, _) = Viewer::open(&socket, Address::Bound(process), AttachMode::Watch)?;
        Input::ClaimControl(operation, [key; 16]).write(&mut viewer.stream)?;
        viewer.wait_control(state)?;
        Ok(viewer)
    };

    let mut owner = claim(1, Claim::Take, Controlling)?;
    let mut standby = claim(2, Claim::Request, Waiting)?;
    for (waiter_leaves_first, waiter_returns_first) in
        [(true, true), (true, false), (false, true), (false, false)]
    {
        if waiter_leaves_first {
            drop(standby);
            wait_viewers(&host, process, 1)?;
            drop(owner);
        } else {
            drop(owner);
            standby.wait_control(Controlling)?;
            drop(standby);
        }
        wait_viewers(&host, process, 0)?;

        if waiter_returns_first {
            standby = claim(2, Claim::Request, Controlling)?;
            owner = claim(1, Claim::Request, Controlling)?;
            standby.wait_control(Waiting)?;
        } else {
            owner = claim(1, Claim::Request, Controlling)?;
            standby = claim(2, Claim::Request, Waiting)?;
        }
    }
    Ok(())
}

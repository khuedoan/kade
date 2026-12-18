use super::Destination;
use anyhow::{Result, bail, ensure};
use kade_client::terminal::Opening;
use kade_protocol::api::block::TerminalBinding;
use kade_protocol::terminal::{Address, AttachMode, Geometry, GridSize, Input};
use kade_protocol::{Rejection, frame};
use kade_transport::local;
use rustix::event::{self, PollFd, PollFlags, Timespec};
use rustix::io::{self as rustix_io, Errno};
use rustix::termios::{self, OptionalActions, Termios};
use signal_hook::flag;
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

struct RawTerminal(Termios);

impl RawTerminal {
    fn enter() -> io::Result<Self> {
        let saved = rustix_io::retry_on_intr(|| termios::tcgetattr(io::stdin()))?;
        let mut raw = saved.clone();
        raw.make_raw();
        rustix_io::retry_on_intr(|| termios::tcsetattr(io::stdin(), OptionalActions::Now, &raw))?;
        Ok(Self(saved))
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        if let Err(error) = rustix_io::retry_on_intr(|| {
            termios::tcsetattr(io::stdin(), OptionalActions::Now, &self.0)
        }) {
            tracing::error!(%error, "Cannot restore terminal settings");
        }
    }
}

fn tty_size() -> Option<Geometry> {
    let size = termios::tcgetwinsize(io::stdin()).ok()?;

    // Some PTYs report zero until their first resize. Keep the last usable size.
    let grid = GridSize {
        columns: size.ws_col,
        rows: size.ws_row,
    };
    (size.ws_row != 0 && size.ws_col != 0)
        .then(|| grid.clamped().try_into().ok())
        .flatten()
}

pub(super) fn attach(destination: &Destination, binding: &TerminalBinding) -> Result<()> {
    use std::io::IsTerminal as _;

    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "Terminal attachment requires an interactive TTY"
    );

    let request = Address::Bound(binding.process).open(AttachMode::Plain, &binding.name);
    let host = destination.host();
    if let Some(path) = host.workspace_socket() {
        let mut socket = local::connect(path)?;
        Opening::bind(&mut socket, request)?;
        return interact(socket.try_clone()?, socket, || Ok(()));
    }

    let stream = host.bind_terminal(request)?;
    let mut read = stream.read;
    let (output_stream, mut relay) = UnixStream::pair()?;
    let receive = thread::Builder::new()
        .name("kade-tty-output".into())
        .spawn(move || io::copy(&mut read, &mut relay))?;
    interact(output_stream, stream.write, || {
        receive.join().expect("terminal reader panicked")?;
        Ok(())
    })
}

fn interact(
    mut output_stream: impl AsFd + Read,
    mut commands: impl Write,
    on_eof: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let stopping = Arc::new(AtomicBool::new(false));
    for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGINT] {
        flag::register(signal, Arc::clone(&stopping))?;
    }

    let _raw = RawTerminal::enter()?;
    let mut input = io::stdin();
    let mut output = io::stdout().lock();
    let mut buffer = [0; frame::FRAME_LIMIT];
    let mut last_size = None;
    let timeout = Timespec::try_from(Duration::from_millis(200))?;

    while !stopping.load(Ordering::Relaxed) {
        if let Some(size) = tty_size()
            && last_size != Some(size)
        {
            Input::Fit(size).write(&mut commands)?;
            last_size = Some(size);
        }

        let mut fds = [
            PollFd::new(&input, PollFlags::IN),
            PollFd::new(&output_stream, PollFlags::IN),
        ];
        match event::poll(&mut fds, Some(&timeout)) {
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
        }

        let [stdin_ready, host_ready] = fds.map(|fd| !fd.revents().is_empty());
        if stdin_ready {
            let count = input.read(&mut buffer)?;
            let detach = buffer[..count].iter().position(|&byte| byte == 0x1d);
            let bytes = &buffer[..detach.unwrap_or(count)];
            if !bytes.is_empty() {
                frame::write_frame(&mut commands, b'i', bytes)?;
            }

            if count == 0 || detach.is_some() {
                break;
            }
        }

        if host_ready {
            let (kind, bytes) = match frame::read_frame(&mut output_stream) {
                Ok(frame) => frame,
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return on_eof(),
                Err(error) => return Err(error.into()),
            };

            match kind {
                b'o' => {
                    output.write_all(&bytes)?;
                    output.flush()?;
                }
                b'x' => break,
                b'e' => return Err(Rejection::decode(&bytes)?.into()),
                _ => bail!("Unexpected terminal response"),
            }
        }
    }

    Ok(())
}

use super::update::Watch;
use kade_transport::local::{UnixListener, UnixStream};
use kade_transport::{ExistingSocket, SocketPath, local};
use rustix::event::{self, PollFd, PollFlags, Timespec};
use rustix::io::Errno;
use rustix::system;
use signal_hook::low_level::pipe;
use std::io;
use std::path::Path;

pub(super) fn name() -> Option<String> {
    Some(system::uname().nodename().to_str().ok()?.to_owned())
}

pub(super) fn bind(path: &Path) -> io::Result<(UnixListener, SocketPath)> {
    let address = local::address(path)?;
    let path = address.as_ref();
    if let Some(previous) = ExistingSocket::at(path)? {
        previous.reclaim(UnixStream::connect(path))?;
    }
    SocketPath::bind(path)
}

pub(super) fn reserve_workspace_descriptors() {
    use kade_protocol::api::window::MAX_HOSTED_TERMINALS;

    const PTY_MASTER: u64 = 1;
    const PTY_READER_AND_WRITER: u64 = 2;
    const PTY_POLL_DUPLICATE: u64 = 1;
    const READER_WAKE_PAIR: u64 = 2;
    const SPARE_PER_TERMINAL: u64 = 2;

    let retained = PTY_MASTER + PTY_READER_AND_WRITER + PTY_POLL_DUPLICATE + READER_WAKE_PAIR;
    let needed = (retained + SPARE_PER_TERMINAL) * MAX_HOSTED_TERMINALS as u64;
    if let Err(error) = kade_paths::reserve_file_descriptors(needed) {
        tracing::debug!(%error, "Cannot raise the host file descriptor limit");
    }
}

pub(super) fn poll(listener: &UnixListener) -> io::Result<impl FnMut(Watch<'_>) -> io::Result<()>> {
    let (signals, wake) = UnixStream::pair()?;
    for signal in [libc::SIGINT, libc::SIGTERM] {
        pipe::register(signal, wake.try_clone()?)?;
    }
    Ok(move |watch: Watch<'_>| {
        let control = match watch {
            Watch::Accept(socket) => PollFd::new(socket, PollFlags::IN),
            Watch::Read(stream, _) => PollFd::new(stream, PollFlags::IN),
        };
        let mut pending = [
            PollFd::new(listener, PollFlags::IN),
            PollFd::new(&signals, PollFlags::IN),
            control,
        ];
        let timeout = Timespec::try_from(watch.timeout()).expect("bounded listener wait");
        if let Err(error) = event::poll(&mut pending, Some(&timeout))
            && error != Errno::INTR
        {
            return Err(error.into());
        }
        Ok(())
    })
}

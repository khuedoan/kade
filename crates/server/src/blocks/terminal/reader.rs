use portable_pty::MasterPty;
use rustix::event::{self, PollFd, PollFlags, Timespec};
use rustix::io as rustix_io;
use std::io::{self, Read, Write};
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::time::Instant;

pub(super) struct ReaderPoll {
    pty: OwnedFd,
    wake: UnixStream,
}

impl ReaderPoll {
    pub(super) fn try_new(master: &dyn MasterPty) -> io::Result<(Self, UnixStream)> {
        let fd = master.as_raw_fd().ok_or(io::ErrorKind::Unsupported)?;
        #[expect(unsafe_code, reason = "MasterPty exposes only the raw descriptor")]
        // SAFETY: The borrowed master keeps its descriptor open until we duplicate it.
        let pty = unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?;

        let (wake, sender) = UnixStream::pair()?;
        sender.set_nonblocking(true)?;
        // Duplicated PTY descriptors share status flags. Both directions handle EAGAIN.
        rustix_io::ioctl_fionbio(&pty, true)?;
        Ok((Self { pty, wake }, sender))
    }

    fn ready(&self, interest: PollFlags, timeout: Option<&Timespec>) -> bool {
        let mut fds = [
            PollFd::new(&self.pty, interest),
            PollFd::new(&self.wake, PollFlags::IN),
        ];

        rustix_io::retry_on_intr(|| event::poll(&mut fds, timeout)).is_ok()
            && fds[1].revents().is_empty()
            && !fds[0].revents().is_empty()
    }

    pub(super) fn gather(
        &self,
        reader: &mut dyn Read,
        buffer: &mut [u8],
        idle: impl Fn() -> bool,
    ) -> usize {
        let mut len = 0;
        let mut spins = 0;
        let mut bridge_start: Option<Instant> = None;
        while len < buffer.len() {
            if len == 0 && !self.ready(PollFlags::IN, None) {
                break;
            }
            match reader.read(&mut buffer[len..]) {
                Ok(0) => break,
                Ok(n) => {
                    len += n;
                    spins = 0;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if len == 0 {
                        continue;
                    }
                    let elapsed = bridge_start.map_or(0, |start| start.elapsed().as_millis());
                    match gap(len, spins, elapsed, idle()) {
                        Gap::Deliver => break,
                        Gap::Spin => spins += 1,
                        Gap::Poll => {
                            bridge_start.get_or_insert_with(Instant::now);
                            if !self.ready(
                                PollFlags::IN,
                                Some(&Timespec {
                                    tv_sec: 0,
                                    tv_nsec: 1_000_000,
                                }),
                            ) {
                                break;
                            }
                        }
                    }
                }
                Err(_) => break,
            }
        }
        len
    }

    // After waitpid, POLLHUP means that only buffered output remains.
    pub(super) fn writers_remain(&self) -> bool {
        let mut fds = [PollFd::new(&self.pty, PollFlags::IN)];
        rustix_io::retry_on_intr(|| event::poll(&mut fds, Some(&Timespec::default()))).is_ok()
            && !fds[0].revents().intersects(PollFlags::HUP | PollFlags::ERR)
    }
}

pub(super) fn wake(mut reader: &UnixStream) {
    use std::io::Write as _;

    if let Err(error) = reader.write_all(&[1])
        && error.kind() != io::ErrorKind::WouldBlock
    {
        tracing::warn!(kind = ?error.kind(), "Cannot wake terminal reader");
    }
}

enum Gap {
    Deliver,
    Spin,
    Poll,
}

const fn gap(bytes: usize, spins: usize, elapsed_ms: u128, idle: bool) -> Gap {
    if bytes < 1024 {
        Gap::Deliver
    } else if spins < 16 {
        Gap::Spin
    } else if idle || elapsed_ms >= 3 {
        Gap::Deliver
    } else {
        Gap::Poll
    }
}

pub(super) struct Cancellable<'a> {
    pub(super) writer: &'a mut dyn Write,
    pub(super) poll: &'a ReaderPoll,
}

impl Write for Cancellable<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            match self.writer.write(bytes) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if !self.poll.ready(PollFlags::OUT, None) {
                        return Err(io::ErrorKind::BrokenPipe.into());
                    }
                }
                result => return result,
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

#[test]
fn lean_read_gaps() {
    let traces = include_str!("../../../tests/fixtures/reader.txt");
    assert_eq!(traces.lines().count(), 120);
    for line in traces.lines() {
        let mut fields = line.split_ascii_whitespace();
        let bytes = fields.next().unwrap().parse().unwrap();
        let spins = fields.next().unwrap().parse().unwrap();
        let elapsed = fields.next().unwrap().parse().unwrap();
        let idle = fields.next().unwrap().parse().unwrap();
        let actual = match gap(bytes, spins, elapsed, idle) {
            Gap::Spin => "spin",
            Gap::Poll => "poll",
            Gap::Deliver => "deliver",
        };
        assert_eq!(fields.next(), Some(actual), "{line}");
    }
}

#[test]
fn cancellation_interrupts_a_blocked_write() -> io::Result<()> {
    use std::os::fd::AsFd as _;
    use std::thread;
    let (mut writer, _peer) = UnixStream::pair()?;
    writer.set_nonblocking(true)?;
    while writer.write(&[0; 16384]).is_ok() {}
    let (read, send) = UnixStream::pair()?;
    let poll = ReaderPoll {
        pty: writer.as_fd().try_clone_to_owned()?,
        wake: read,
    };
    let job = thread::spawn(move || {
        Cancellable {
            writer: &mut writer,
            poll: &poll,
        }
        .write_all(&[1; 16384])
    });
    wake(&send);
    assert_eq!(
        job.join().unwrap().unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    Ok(())
}

#[test]
fn lean_refills() -> io::Result<()> {
    use std::os::fd::AsFd as _;

    let trace = include_str!("../../../tests/fixtures/refill.txt");
    let mut buffer = [0; 2048];
    for steps in trace.lines().collect::<Vec<_>>().chunks(5) {
        let (mut reader, mut peer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        peer.set_nonblocking(true)?;
        let (wake_reader, cancel) = UnixStream::pair()?;
        let poll = ReaderPoll {
            pty: reader.as_fd().try_clone_to_owned()?,
            wake: wake_reader,
        };
        for line in steps {
            let [index, stop, bytes, expected]: [usize; 4] = line
                .split_ascii_whitespace()
                .map(|v| v.parse().unwrap())
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            let value = u8::try_from(index + 1).unwrap();
            if index <= stop {
                peer.write_all(&vec![value; bytes])?;
            }
            if index == stop {
                wake(&cancel);
            }
            let n = poll.gather(&mut reader, &mut buffer, || true);
            assert_eq!(n, expected, "{line}");
            assert!(buffer[..n].iter().all(|byte| *byte == value));
        }
    }
    Ok(())
}

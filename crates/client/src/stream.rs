//! An open stream to a server, whatever transport carries it.

use kade_protocol::frame;
use kade_transport::local::UnixStream;
use std::io::{self, Read, Write};
use std::net::Shutdown;

/// An open stream with independent read and write handles.
pub struct Stream {
    /// Incoming frames from the host.
    pub read: Box<dyn Read + Send>,
    /// Outgoing frames. A failed write also wakes a blocked reader where the transport permits
    /// it.
    pub write: Box<dyn Write + Send>,
}

struct LocalWriter(UnixStream);

impl Write for LocalWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for LocalWriter {
    fn drop(&mut self) {
        drop(self.0.shutdown(Shutdown::Write));
    }
}

impl Stream {
    /// Pair the halves of an open stream.
    pub fn new(read: impl Read + Send + 'static, write: impl Write + Send + 'static) -> Self {
        Self {
            read: Box::new(read),
            write: Box::new(write),
        }
    }

    /// Split a Unix stream. Dropping the writer signals EOF without closing the reader.
    /// A failed write shuts down both directions.
    ///
    /// # Errors
    /// Return an error if the socket handle cannot be duplicated.
    pub fn unix(stream: UnixStream) -> io::Result<Self> {
        let read = stream.try_clone()?;
        let write = frame::paired_writer(LocalWriter(stream), |socket| {
            drop(socket.0.shutdown(Shutdown::Both));
        });
        Ok(Self::new(read, write))
    }
}

#[cfg(test)]
#[test]
fn dropping_the_writer_leaves_the_peer_free_to_send_its_reply() -> io::Result<()> {
    use std::time::Duration;
    let (socket, mut peer) = UnixStream::pair()?;
    peer.set_read_timeout(Some(Duration::from_secs(1)))?;
    let mut link = Stream::unix(socket)?;
    link.write.write_all(b"claim")?;
    drop(link.write);
    let mut bytes = Vec::new();
    peer.read_to_end(&mut bytes)?;
    assert_eq!(bytes, b"claim");
    peer.write_all(b"released")?;
    drop(peer);
    bytes.clear();
    link.read.read_to_end(&mut bytes)?;
    assert_eq!(bytes, b"released");
    Ok(())
}

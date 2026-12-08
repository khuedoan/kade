//! Read and write Kade's length-prefixed frames and multi-frame messages.

use std::io::{self, Read, Write};

/// Maximum number of payload bytes per frame.
pub const FRAME_LIMIT: usize = 16_384;
/// One operation byte and a big-endian 32-bit payload length.
pub const HEADER_LEN: usize = 5;

/// A terminal cannot keep using a stream with a partial frame. Wake its
/// reader on a permanent error, even if the peer keeps the other half open.
pub fn paired_writer<W: Write>(writer: W, wake: impl Fn(&W)) -> impl Write {
    PairedWriter { writer, wake }
}

struct PairedWriter<W, F> {
    writer: W,
    wake: F,
}

impl<W: Write, F: Fn(&W)> Write for PairedWriter<W, F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let result = self.writer.write(bytes);
        match &result {
            Ok(0) if !bytes.is_empty() => (self.wake)(&self.writer),
            Err(e) if e.kind() != io::ErrorKind::Interrupted => (self.wake)(&self.writer),
            _ => (),
        }
        result
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush().inspect_err(|error| {
            if error.kind() != io::ErrorKind::Interrupted {
                (self.wake)(&self.writer);
            }
        })
    }
}

/// Write and flush one frame. An interruption retries only the pending operation.
///
/// # Errors
///
/// Rejects oversized payloads before writing. After any I/O failure the peer
/// may have received some or all of the frame. Discard the stream on failure.
pub fn write_frame(writer: &mut dyn Write, op: u8, data: &[u8]) -> io::Result<()> {
    if data.len() > FRAME_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Kade frame is too large",
        ));
    }

    let len = u32::try_from(data.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let [a, b, c, d] = len.to_be_bytes();
    writer.write_all(&[op, a, b, c, d])?;
    writer.write_all(data)?;

    loop {
        match writer.flush() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

/// Decode the operation and payload length before allocating a buffer.
///
/// # Errors
///
/// Rejects a length greater than [`FRAME_LIMIT`].
pub fn decode_header([op, a, b, c, d]: [u8; HEADER_LEN]) -> io::Result<(u8, usize)> {
    let len = usize::try_from(u32::from_be_bytes([a, b, c, d]))
        .map_err(|_| io::ErrorKind::InvalidData)?;
    if len > FRAME_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Kade frame size",
        ));
    }
    Ok((op, len))
}

/// Read exactly one frame and leave any following frames in the stream.
///
/// # Errors
///
/// Fails on an invalid length, an incomplete frame or a read error.
pub fn read_frame(r: &mut dyn Read) -> io::Result<(u8, Vec<u8>)> {
    let mut header = [0; HEADER_LEN];
    r.read_exact(&mut header)?;
    let (op, len) = decode_header(header)?;

    let mut data = vec![0; len];
    r.read_exact(&mut data)?;
    Ok((op, data))
}

/// Maximum size of a message after the receiver joins its frames.
pub const MAX_MESSAGE_BYTES: usize = 2 * 1024 * 1024;

/// Use an empty first frame to announce a message that spans frames.
///
/// # Errors
///
/// Rejects empty messages and messages over 2 MiB. Stops at the first failed frame.
pub fn write_message(writer: &mut dyn Write, op: u8, data: &[u8]) -> io::Result<()> {
    if data.is_empty() || data.len() > MAX_MESSAGE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid message size (maximum 2 MiB)",
        ));
    }
    if data.len() <= FRAME_LIMIT {
        return write_frame(writer, op, data);
    }
    write_frame(writer, op, &[])?;
    for chunk in data.chunks(FRAME_LIMIT) {
        write_frame(writer, b'i', chunk)?;
    }
    write_frame(writer, b'x', &[])
}

/// Finish a chunked message if the first frame had an empty payload.
///
/// # Errors
///
/// Fails on a read error, an invalid chunk sequence or a message over 2 MiB.
pub fn read_message(reader: &mut dyn Read, data: Vec<u8>) -> io::Result<Vec<u8>> {
    if !data.is_empty() {
        return Ok(data);
    }
    let mut data = Vec::new();
    loop {
        let (op, chunk) = read_frame(reader)?;
        if append_message(&mut data, op, &chunk)? {
            return Ok(data);
        }
    }
}

pub(crate) fn append_message(data: &mut Vec<u8>, op: u8, chunk: &[u8]) -> io::Result<bool> {
    if op == b'x' && chunk.is_empty() && data.len() > FRAME_LIMIT {
        return Ok(true);
    }
    if op != b'i'
        || chunk.is_empty()
        || chunk.len() > FRAME_LIMIT
        || !data.len().is_multiple_of(FRAME_LIMIT)
        || data.len() + chunk.len() > MAX_MESSAGE_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid message frame",
        ));
    }
    data.extend_from_slice(chunk);
    Ok(false)
}

#[cfg(test)]
mod tests;

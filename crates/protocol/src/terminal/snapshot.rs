//! Inspect Ghostty snapshot v1 framing. Ghostty validates the checksums and
//! decodes the terminal. Optional records can occur between known records.

use super::SNAPSHOT_RECORD_LIMIT;

const ENVELOPE: &[u8] = b"GHOSTSNP\x01\x00";
const HEADER: usize = 10;

fn record<'a>(bytes: &mut &'a [u8]) -> Option<(u16, &'a [u8])> {
    let (header, body) = bytes.split_first_chunk::<HEADER>()?;
    let tag = u16::from_le_bytes(header[..2].try_into().ok()?);
    let size = u32::from_le_bytes(header[2..6].try_into().ok()?) as usize;
    let (payload, tail) = body.split_at_checked(size)?;
    *bytes = tail;
    Some((tag, payload))
}

/// Read whether the latest cursor style selection on either screen used the default.
/// Return `None` if the terminal record does not precede the screen records.
#[must_use]
pub fn uses_default_cursor(bytes: &[u8]) -> Option<bool> {
    // See terminal_header.cursor_is_default in Ghostty's snapshot.ksy.
    const CURSOR_OFFSET: usize = 29;

    let mut rest = bytes.strip_prefix(ENVELOPE)?;
    loop {
        match record(&mut rest)? {
            (1, body) => return Some(*body.get(CURSOR_OFFSET)? == 1),
            (5 | 6, _) => return None,
            _ => {}
        }
    }
}

/// Return the exclusive end offset and Kade marker of each transferable part.
/// A truncated or unsupported snapshot, or a part over the wire limit, returns
/// `None` so the host can fall back to replay.
#[must_use]
pub fn snapshot_spans(bytes: &[u8]) -> Option<Vec<(usize, u8)>> {
    let mut rest = bytes.strip_prefix(ENVELOPE)?;
    let mut spans = Vec::new();
    let mut start = 0;

    loop {
        let (tag, _) = record(&mut rest)?;
        let end = bytes.len() - rest.len();
        let (stop, marker) = match tag {
            5 if spans.is_empty() => (end, b'r'),
            3 if !spans.is_empty() => {
                // The decoder reads ahead to check for a Kitty placement record.
                let mut ahead = rest;
                let (next, _) = record(&mut ahead)?;
                let stop = if next == 10 {
                    bytes.len() - ahead.len()
                } else {
                    end + HEADER
                };
                (stop, b'p')
            }
            9 if !spans.is_empty() => (end, b'p'),
            6 if !spans.is_empty() && rest.is_empty() => (end, b'd'),
            5 | 6 => return None,
            _ => continue,
        };

        if stop.checked_sub(start)? > SNAPSHOT_RECORD_LIMIT {
            return None;
        }
        spans.push((stop, marker));
        if marker == b'd' {
            return Some(spans);
        }
        start = stop;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn append(bytes: &mut Vec<u8>, tag: u16, payload: &[u8]) -> usize {
        bytes.extend(tag.to_le_bytes());
        bytes.extend(u32::try_from(payload.len()).unwrap().to_le_bytes());
        bytes.extend([0; 4]);
        bytes.extend(payload);
        bytes.len()
    }

    #[test]
    fn cursor_header_skips_optional_records_and_stops_at_the_terminal_boundary() {
        let mut bytes = ENVELOPE.to_vec();
        append(&mut bytes, 500, &[1; 40]);
        let mut header = [0; 30];
        header[29] = 1;
        append(&mut bytes, 1, &header);

        for cut in 0..bytes.len() {
            assert_eq!(uses_default_cursor(&bytes[..cut]), None);
        }
        assert_eq!(uses_default_cursor(&bytes), Some(true));

        let mut short = ENVELOPE.to_vec();
        append(&mut short, 1, &header[..29]);
        append(&mut short, 2, &header);
        assert_eq!(uses_default_cursor(&short), None);

        let mut late = ENVELOPE.to_vec();
        append(&mut late, 5, &[]);
        append(&mut late, 1, &header);
        append(&mut late, 6, &[]);
        assert_eq!(uses_default_cursor(&late), None);
    }

    #[test]
    fn history_reads_the_next_header_and_any_placement_payload_exactly_once() {
        let mut bytes = ENVELOPE.to_vec();
        let screen = append(&mut bytes, 5, &[]);
        let page = append(&mut bytes, 3, &[1]);
        append(&mut bytes, 3, &[2]);
        let placement = append(&mut bytes, 10, &[3; 25]);
        let image = append(&mut bytes, 9, &[4; 23]);
        let end = append(&mut bytes, 6, &[]);

        for cut in 0..bytes.len() {
            assert_eq!(snapshot_spans(&bytes[..cut]), None);
        }
        assert_eq!(
            snapshot_spans(&bytes),
            Some(vec![
                (screen, b'r'),
                (page + HEADER, b'p'),
                (placement, b'p'),
                (image, b'p'),
                (end, b'd'),
            ])
        );

        append(&mut bytes, 6, &[]);
        assert_eq!(snapshot_spans(&bytes), None);
    }

    #[test]
    fn a_record_cannot_cross_the_input_or_wire_limit() {
        let mut bytes = ENVELOPE.to_vec();
        append(&mut bytes, 5, &[]);
        let start = bytes.len();
        let mut image = vec![0; SNAPSHOT_RECORD_LIMIT - HEADER];

        for fits in [true, false] {
            bytes.truncate(start);
            append(&mut bytes, 9, &image);
            append(&mut bytes, 6, &[]);
            assert_eq!(snapshot_spans(&bytes).is_some(), fits);
            image.push(0);
        }

        bytes[start + 2..start + 6].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(snapshot_spans(&bytes), None);
    }
}

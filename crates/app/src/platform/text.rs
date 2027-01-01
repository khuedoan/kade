use std::iter;
use std::ops::Range;

pub(crate) fn utf16_byte_range(text: &str, range: Range<usize>) -> Option<Range<usize>> {
    if range.start > range.end {
        return None;
    }

    let mut start = None;
    let mut offset = 0;

    for (byte, next) in text
        .char_indices()
        .map(|(byte, c)| (byte, c.len_utf16()))
        .chain(iter::once((text.len(), 0)))
    {
        if offset == range.start {
            start = Some(byte);
        }

        if offset == range.end {
            return Some(start?..byte);
        }

        offset += next;
    }

    None
}

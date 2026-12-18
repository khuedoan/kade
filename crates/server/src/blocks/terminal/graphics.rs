//! Resolve Kitty file references on the machine running the PTY. Only pixel data goes on the wire.

mod source;

use self::source::Source;
use data_encoding::BASE64;
use flate2::write::ZlibEncoder;
use flate2::{Compression, Decompress, FlushDecompress, Status};
use kade_terminal::graphics::{self, IMAGE_LIMIT, MAX_SIDE};
use std::collections::BTreeMap;
use std::fmt::Write as _;

// Each three input bytes yield four of the protocol's 4096 Base64 bytes.
const CHUNK: usize = 4096 / 4 * 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Medium {
    File,
    Temporary,
    Shared,
}

pub(super) enum Transfer {
    Pass,
    Response(Option<Vec<u8>>),
    Direct(Image),
}

pub(super) struct Image {
    header: String,
    continuation: String,
    pixels: Vec<u8>,
}

impl Image {
    pub(super) fn chunks(&self) -> impl Iterator<Item = Vec<u8>> + '_ {
        let chunks = self.pixels.chunks(CHUNK);
        let count = chunks.len();

        chunks.enumerate().map(move |(index, pixels)| {
            let header = if index == 0 {
                &self.header
            } else {
                &self.continuation
            };

            let more = u8::from(index + 1 < count);
            let mut frame = format!("\x1b_G{header}m={more};");
            BASE64.encode_append(pixels, &mut frame);
            frame.push_str("\x1b\\");
            frame.into_bytes()
        })
    }
}

fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = Decompress::new(true);
    let mut output = Vec::with_capacity(IMAGE_LIMIT + 1);
    let status = decoder
        .decompress_vec(data, &mut output, FlushDecompress::Finish)
        .ok()?;

    (status == Status::StreamEnd
        && decoder.total_in() == data.len() as u64
        && output.len() <= IMAGE_LIMIT)
        .then_some(output)
}

struct Header<'sequence>(BTreeMap<u8, &'sequence str>);

impl<'sequence> Header<'sequence> {
    fn parse(bytes: &'sequence [u8]) -> Option<Self> {
        let mut fields = BTreeMap::new();

        for field in bytes.split(|&b| b == b',') {
            let [key, b'=', value @ ..] = field else {
                return None;
            };

            let value = str::from_utf8(value).ok()?;
            let valid = match key {
                b'a' => matches!(value, "t" | "T" | "q" | "f"),
                b't' => matches!(value, "f" | "s" | "t"),
                b'f' => matches!(value, "100" | "24" | "32"),
                b'm' => value == "0",
                b'o' => value == "z",
                b'q' => matches!(value, "0" | "1" | "2"),
                b'C' | b'U' => matches!(value, "0" | "1"),
                b'z' | b'H' | b'V' => !value.starts_with('+') && value.parse::<i32>().is_ok(),
                key if b"svSOiIpxywhXYcrPQ".contains(key) => {
                    !value.starts_with('+') && value.parse::<u32>().is_ok()
                }
                _ => false,
            };
            if !valid || value.len() > 11 || fields.insert(*key, value).is_some() {
                return None;
            }
        }

        Some(Self(fields))
    }

    fn value(&self, key: u8) -> Option<&str> {
        self.0.get(&key).copied()
    }

    fn reply(&self, status: &str) -> Transfer {
        if self.value(b'q') == Some("2") || status == "OK" && self.value(b'q') == Some("1") {
            return Transfer::Response(None);
        }

        let mut ids = String::new();

        for key in *b"iIp" {
            if key == b'p' && ids.is_empty() {
                break;
            }

            if let Some(id) = self.value(key).and_then(|value| value.parse::<u32>().ok())
                && id != 0
            {
                if !ids.is_empty() {
                    ids.push(',');
                }
                write!(ids, "{}={id}", char::from(key)).expect("writing to a String cannot fail");
            }
        }

        Transfer::Response(
            (!ids.is_empty()).then(|| format!("\x1b_G{ids};{status}\x1b\\").into_bytes()),
        )
    }

    fn load(&self, payload: &[u8]) -> Option<Transfer> {
        use std::io::Write as _;

        let medium = match self.value(b't')? {
            "f" => Medium::File,
            "t" => Medium::Temporary,
            "s" => Medium::Shared,
            _ => return None,
        };
        let action = self.value(b'a').unwrap_or("t");
        let format = self.value(b'f').unwrap_or("32");
        if self.value(b'i').is_some() && self.value(b'I').is_some()
            || action == "q" && self.value(b'i')?.parse::<u32>().ok()? == 0
        {
            return None;
        }

        let name = crate::decode_base64(payload).ok()?;
        let offset = self.value(b'O').unwrap_or("0").parse().ok()?;
        let mut length = self.value(b'S').map(str::parse).transpose().ok()?;

        // kitten icat --detect-support reports the name length for its one-pixel probes.
        if action == "q"
            && medium != Medium::File
            && format == "24"
            && self.value(b's') == Some("1")
            && self.value(b'v') == Some("1")
            && offset == 0
            && length == Some(name.len() as u64)
            && self.value(b'o').is_none()
        {
            length = None;
        }

        let mut source = Source::open(&name, medium, format != "100").ok()?;
        let mut data = source.read(offset, length).ok()?;
        if self.value(b'o').is_some() {
            data = inflate(&data)?;
        }

        let (width, height, channels, mut pixels) = if format == "100" {
            let (width, height, rgba) = graphics::decode_png(&data)?;
            (width, height, 4, rgba)
        } else {
            let width: u32 = self.value(b's')?.parse().ok()?;
            let height: u32 = self.value(b'v')?.parse().ok()?;
            let channels = if format == "24" { 3 } else { 4 };
            if width > MAX_SIDE
                || height > MAX_SIDE
                || data.is_empty()
                || data.len() != (width * height * channels) as usize
            {
                return None;
            }

            (width, height, channels, data)
        };

        if action == "q" {
            source.finish().ok()?;
            return Some(self.reply("OK"));
        }

        let mut header = format!("t=d,f={},s={width},v={height},", channels * 8);
        if pixels.len() > CHUNK {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
            encoder.write_all(&pixels).ok()?;
            let compressed = encoder.finish().ok()?;
            if compressed.len() < pixels.len() {
                pixels = compressed;
                header.push_str("o=z,");
            }
        }

        let mut continuation = String::new();
        for (&key, value) in &self.0 {
            if !b"tfsvoSOm".contains(&key) {
                write!(header, "{}={value},", char::from(key)).ok()?;
            }

            if key == b'q' || (key == b'a' && action == "f") {
                write!(continuation, "{}={value},", char::from(key)).ok()?;
            }
        }

        source.finish().ok()?;
        Some(Transfer::Direct(Image {
            header,
            continuation,
            pixels,
        }))
    }
}

pub(super) fn resolve(body: &[u8]) -> Transfer {
    let Some(command) = body.strip_prefix(b"G") else {
        return Transfer::Pass;
    };

    let mut parts = command.splitn(2, |&b| b == b';');
    let fields = parts.next().unwrap_or_default();
    if !fields
        .split(|&b| b == b',')
        .any(|field| matches!(field, b"t=f" | b"t=t" | b"t=s"))
    {
        return Transfer::Pass;
    }

    let Some(header) = Header::parse(fields) else {
        return Transfer::Response(None);
    };

    header
        .load(parts.next().unwrap_or_default())
        .unwrap_or_else(|| header.reply("EBADF:Failed to read image file"))
}

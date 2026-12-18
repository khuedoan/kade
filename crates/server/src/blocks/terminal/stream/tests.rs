use super::Filter;
use crate::blocks::terminal::Output;
use kade_protocol::frame::FRAME_LIMIT;

use data_encoding::{BASE64, BASE64_NOPAD};
use kade_terminal::graphics::IMAGE_LIMIT;
use std::fs;
use std::os::unix::fs as unix;
use std::path::Path;
use std::process::Command;
use tempfile::Builder;

const OK: &[u8] = b"\x1b_Gi=7;OK\x1b\\";
const DENIED: &[u8] = b"\x1b_Gi=7;EBADF:Failed to read image file\x1b\\";
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP438PwHwAGpAKLG1fEOwAAAABJRU5ErkJggg==";

fn request(fields: &str, path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt as _;

    let name = BASE64_NOPAD.encode(path.as_os_str().as_bytes());
    format!("\x1b_Gi=7,{fields};{name}\x1b\\")
}

fn transfer(bytes: &[u8], step: usize) -> (Vec<u8>, Vec<u8>) {
    let (sender, events) = flume::unbounded();
    let mut filter = Filter::new(sender);

    for data in bytes.chunks(step) {
        filter.write(data).expect("the display receiver is open");
    }
    filter.finish().expect("the display receiver is open");

    let mut display = Vec::new();
    let mut replies = Vec::new();
    for event in events {
        match event {
            Output::Display(data) => {
                assert!(data.len() <= FRAME_LIMIT, "oversized display frame");
                display.extend_from_slice(&data);
            }
            Output::Reply(reply) => replies.extend(reply),
            Output::Report(_) | Output::Restart(_) => panic!("Unexpected program report"),
        }
    }

    (display, replies)
}

#[test]
fn lean_graphics_traces() {
    let dir = tempfile::tempdir().unwrap();
    let mut count = 0;

    for line in include_str!("../../../../tests/fixtures/graphics.tsv").lines() {
        let [medium, marked, offset, size, data, remove] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();

        let (prefix, suffix) = match (medium, marked) {
            ("f", "true") => ("file-", ".rgb"),
            ("t", "true") => ("tty-graphics-protocol-", ""),
            ("s", "true") => ("icat-", ""),
            ("t", _) => ("unmarked-", ".rgb"),
            _ => ("unmarked-", ""),
        };
        count += 1;
        let shared = medium == "s";
        // macOS does not expose shared memory as files.
        if shared && !cfg!(target_os = "linux") {
            continue;
        }
        let root = if shared {
            Path::new("/dev/shm")
        } else {
            dir.path()
        };

        let file = Builder::new()
            .prefix(prefix)
            .suffix(suffix)
            .tempfile_in(root)
            .unwrap();
        fs::write(file.path(), b"abcdefghijkl").unwrap();

        let name = if shared {
            Path::new("/").join(file.path().file_name().unwrap())
        } else {
            file.path().to_owned()
        };
        let mut fields = format!("t={medium},f=24,s=1,v=1,O={offset}");
        if size != "-" {
            fields.push_str(",S=");
            fields.push_str(size);
        }

        let (display, reply) = transfer(request(&fields, &name).as_bytes(), 1);
        assert_eq!(!file.path().exists(), remove == "true", "{line}");

        if data == "-" {
            assert!(display.is_empty(), "{line}");
            assert_eq!(reply, DENIED, "{line}");
        } else {
            let direct = format!(
                "\x1b_Gt=d,f=24,s=1,v=1,i=7,m=0;{}\x1b\\",
                BASE64.encode(data.as_bytes())
            );
            assert_eq!(display, direct.as_bytes(), "{line}");
            assert!(reply.is_empty(), "{line}");
        }
    }

    assert_eq!(count, 210);
}

#[test]
fn query_is_local_and_honors_quiet_levels() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("photo.png");
    let png = BASE64.decode(PNG.as_bytes()).unwrap();
    fs::write(&file, [&png[..], b"unrelated user data"].concat()).unwrap();
    let query = request("a=q,t=f,f=100", &file);
    let missing = dir.path().join("missing");

    for (path, quiet, expected) in [
        (&file, 0, OK),
        (&file, 1, b""),
        (&file, 2, b""),
        (&missing, 0, DENIED),
        (&missing, 1, DENIED),
        (&missing, 2, b""),
    ] {
        let bytes = request(&format!("a=q,t=f,f=100,q={quiet}"), path);
        for step in 1..=bytes.len() {
            let (out, reply) = transfer(bytes.as_bytes(), step);
            assert_eq!(out, b"");
            assert_eq!(reply, expected);
        }
    }

    let command = request("a=T,t=f,f=100,c=10,r=4", &file);
    let (out, reply) = transfer(command.as_bytes(), 6);
    assert_eq!(reply, b"");
    assert_eq!(
        out,
        b"\x1b_Gt=d,f=32,s=1,v=1,a=T,c=10,i=7,r=4,m=0;/4wA/w==\x1b\\"
    );
    assert!(file.exists());

    let text = format!("A\x1bP{query}\x1b]{query}B\x1b_Ga=d,d=A\x1b\\C\x1b");
    assert_eq!(transfer(text.as_bytes(), 1), (text.into_bytes(), vec![]));
}

#[test]
fn rejected_images_cannot_remove_files_or_hold_up_later_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tty-graphics-protocol-damaged");
    let linked = dir.path().join("tty-graphics-protocol-link");
    let fifo = dir.path().join("tty-graphics-protocol-fifo");
    fs::write(&path, b"123").unwrap();
    unix::symlink(&path, &linked).unwrap();
    assert!(
        Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );

    for candidate in [
        dir.path(),
        &path,
        &linked,
        &fifo,
        Path::new("/dev/null"),
        #[cfg(target_os = "linux")]
        Path::new("/proc/self/status"),
    ] {
        let command = request("a=T,t=t,f=100", candidate);
        let (out, reply) = transfer(command.as_bytes(), 1);
        assert_eq!(out, b"");
        assert_eq!(reply, DENIED);
        assert!(candidate.exists());
    }

    for name in [
        "../private",
        "/../private",
        "/dev/shm/test",
        ".",
        "/",
        "a/b",
    ] {
        let command = request("a=q,t=s,f=100", Path::new(name));
        assert_eq!(transfer(command.as_bytes(), 2), (vec![], DENIED.to_vec()));
    }

    let command = request("t=t,f=24,s=1,v=1", &path);
    let partial = command.trim_end_matches("\x1b\\");
    let oversized = "x".repeat(2 * FRAME_LIMIT);
    let text = format!("a{partial}\x18b{partial}\x1ac{partial}{oversized}\x1b\\d");
    assert_eq!(transfer(text.as_bytes(), 11), (b"abcd".to_vec(), vec![]));

    for extra in [
        "m=1",
        "q=4",
        "v=2",
        "z=bad",
        "s=-1",
        "o=z",
        "X=4294967296",
        "a=d",
        "e=1",
    ] {
        let command = request(&format!("t=t,f=24,s=1,v=1,{extra}"), &path);
        let (display, _) = transfer(command.as_bytes(), 2);
        assert_eq!(display, b"");
        assert!(path.exists(), "{extra}");
    }

    fs::hard_link(&path, dir.path().join("also-private")).unwrap();
    assert_eq!(transfer(command.as_bytes(), 32), (vec![], DENIED.to_vec()));
    assert!(path.exists());
}

#[test]
fn maximum_raw_image_keeps_the_order_and_the_chunk_limit() {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write as _;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pixels.rgb");

    let mut state = 7_u32;
    let pixels: Vec<_> = (0..IMAGE_LIMIT)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state.to_le_bytes()[0]
        })
        .collect();
    fs::write(&file, &pixels).unwrap();

    let command = request("a=T,t=f,f=24,s=1024,v=1024,q=2", &file);
    let (out, reply) = transfer(command.as_bytes(), 3);
    assert_eq!(reply, b"");

    let mut restored = Vec::new();
    for chunk in str::from_utf8(&out).unwrap().split_terminator("\x1b\\") {
        let (fields, data) = chunk.split_once(';').unwrap();
        assert!(data.len() <= 4096);
        assert!(fields.starts_with("\x1b_G") && fields.contains("q=2"));
        restored.extend(BASE64.decode(data.as_bytes()).unwrap());
        assert_eq!(fields.ends_with("m=0"), restored.len() == pixels.len());
    }

    assert_eq!(restored.len(), pixels.len());
    assert!(pixels == restored);

    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&vec![0; IMAGE_LIMIT + 1]).unwrap();
    fs::write(&file, encoder.finish().unwrap()).unwrap();
    let bomb = request("t=f,f=24,s=1024,v=1024,o=z", &file);
    assert_eq!(transfer(bomb.as_bytes(), 1), (vec![], DENIED.to_vec()));
}

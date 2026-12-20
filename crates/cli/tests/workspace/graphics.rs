//! Use the attachment protocol to see exactly what a viewer receives.

use crate::fixture::{self, Host};
use base64::engine::general_purpose::STANDARD;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use kade_protocol::frame;
use kade_protocol::terminal::{self, Decoder, Event};
use kade_terminal::{Emulator, Update};
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::Path;

fn name(path: &Path) -> String {
    use base64::Engine as _;

    STANDARD.encode(path.as_os_str().as_encoded_bytes())
}

fn observe(stream: &mut UnixStream, command: Option<&Path>, forbidden: &str) -> Emulator {
    let mut terminal = Emulator::try_new().unwrap();
    let mut decoder = Decoder::default();
    let mut wire = Vec::new();
    let mut display = Vec::new();

    loop {
        let (op, bytes) = frame::read_frame(stream).unwrap();
        wire.extend_from_slice(&bytes);
        let Some(event) = decoder.receive(op, bytes).unwrap() else {
            continue;
        };

        if let Event::Output(data) = &event {
            display.extend_from_slice(data);
        }

        match terminal.apply(event).unwrap() {
            Update::HistoryComplete { .. } => {
                let Some(path) = command else { break };
                let cmd = format!("cat '{}'\r", path.display());
                frame::write_frame(stream, terminal::USER_INPUT, cmd.as_bytes()).unwrap();
            }
            Update::ReplayReady | Update::Exited => panic!("Expected a full snapshot"),
            _ => {}
        }

        if display.windows(8).any(|w| w == b"draw-end") {
            assert!(display.windows(6).any(|w| w == b"_Gt=d,"));
            break;
        }
    }

    assert!(
        !wire
            .windows(forbidden.len())
            .any(|w| w == forbidden.as_bytes())
    );

    terminal
}

#[test]
fn offset_compressed_pixels_survive_after_source_removal() {
    use std::io::Write as _;

    let host = Host::new();
    let source = host.path("tty-graphics-protocol-private.rgb");
    let pixels = [30, 90, 180].repeat(128 * 64);
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&pixels).unwrap();
    let compressed = encoder.finish().unwrap();
    let data = [b"prefix".as_slice(), &compressed, b"suffix"].concat();
    fs::write(&source, data).unwrap();

    let draw = host.path("draw");
    let name = name(&source);
    fs::write(&draw, format!(
        "\x1b[2J\x1b[H\x1b_Ga=T,t=t,i=10,f=24,s=128,v=64,c=10,r=4,o=z,O=6,S={},q=2;{name}\x1b\\draw-end",
        compressed.len()
    )).unwrap();

    for command in [Some(draw.as_path()), None] {
        let mut stream = host.attach(terminal::AttachMode::Active, "main");
        let mut terminal = observe(&mut stream, command, &name);
        assert!(!source.exists());

        let screen = terminal.screen().unwrap();
        assert_eq!(screen.images.len(), 1);
        let (width, height, bgra) = terminal.image_bgra(screen.images[0].key).unwrap();
        assert_eq!((width, height), (128, 64));
        assert_eq!(bgra.len(), 128 * 64 * 4);
        assert!(
            bgra.as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [180, 90, 30, 255])
        );
    }
}

#[test]
fn queries_reply_once_in_order_and_return_to_the_shell() {
    let host = Host::new();
    let file = host.path("pixel.rgb");
    fs::write(&file, b"rgb").unwrap();

    let queries = host.path("queries");
    let valid = name(&file);
    let missing = name(&host.path("missing"));
    fs::write(&queries, format!(
        "\x1b_Ga=q,t=f,i=1,f=24,s=1,v=1;{valid}\x1b\\\x1b_Ga=q,t=f,i=2,f=24,s=1,v=1;{missing}\x1b\\\x1b_Ga=q,t=f,i=3,f=24,s=1,v=1,q=2;{valid}\x1b\\\x1b[5n"
    )).unwrap();

    let result = host.path("reply");
    let done = host.path("done");
    let cmd = format!(
        "old=$(stty -g); stty raw -echo min 0 time 5; cat '{}'; cat > '{}'; stty \"$old\"; echo $$ > '{}'",
        queries.display(),
        result.display(),
        done.display()
    );

    host.run(&["send", "--submit", "main", &cmd]);
    fixture::wait_for("the prompt after the Kitty probes", || {
        done.exists().then_some(())
    });

    assert_eq!(
        fs::read(result).unwrap(),
        b"\x1b_Gi=1;OK\x1b\\\x1b_Gi=2;EBADF:Failed to read image file\x1b\\\x1b[0n"
    );
    assert!(file.exists());
}

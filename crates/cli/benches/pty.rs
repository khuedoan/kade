//! Measure real PTY input and output over the local desktop protocol.
#[path = "../tests/support/desktop.rs"]
mod desktop;

use anyhow::{Result, ensure};
use desktop::Server;
use kade_client::terminal::Opening;
use kade_protocol::frame;
use kade_protocol::terminal::{Address, AttachMode, Decoder, Event, Input, SnapshotMarker};
use kade_transport::local::UnixStream as Stream;
use std::io::{self, Read as _, Write as _};
use std::time::{Duration, Instant};
use std::{env, str};

const PASTE: usize = 256 * 1024;
const ECHOES: usize = 64;
const CHUNKS: usize = 64;
const BLOCK: usize = 32 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

fn child() -> Result<()> {
    let mut input = io::stdin();
    let mut output = io::stdout();
    output.write_all(b"!")?;
    output.flush()?;
    let mut byte = [0];
    for _ in 0..ECHOES {
        input.read_exact(&mut byte)?;
        output.write_all(&byte)?;
        output.flush()?;
    }
    let mut paste = vec![0; PASTE];
    input.read_exact(&mut paste)?;
    ensure!(paste.iter().all(|b| *b == b'x'));
    output.write_all(b"!")?;
    output.flush()?;
    for value in [0, b'a'] {
        input.read_exact(&mut byte)?;
        paste[..BLOCK].fill(value);
        for _ in 0..CHUNKS {
            output.write_all(&paste[..BLOCK])?;
        }
        output.flush()?;
    }
    Ok(())
}

fn receive(stream: &mut Stream, expected: u8, mut left: usize) -> Result<()> {
    let end = Instant::now() + TIMEOUT;
    while left > 0 {
        ensure!(Instant::now() < end, "PTY output timed out");
        let (op, bytes) = frame::read_frame(stream)?;
        ensure!(
            op == b'o' && bytes.len() <= left && bytes.iter().all(|b| *b == expected),
            "unexpected PTY frame {op} with {} bytes, {left} remaining",
            bytes.len()
        );
        left -= bytes.len();
    }
    Ok(())
}

fn watch(socket: &Server, name: &str) -> Result<Stream> {
    let mut stream = socket.connect()?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    Opening::bind(&mut stream, Address::Lookup.open(AttachMode::Watch, name))?;
    let mut decoder = Decoder::default();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        ensure!(
            Instant::now() < deadline,
            "Timed out before the first screen"
        );
        let (op, bytes) = frame::read_frame(&mut stream)?;
        if let Some(Event::Snapshot(SnapshotMarker::Screen | SnapshotMarker::ReplayReady, _)) =
            decoder.receive(op, bytes)?
        {
            return Ok(stream);
        }
    }
}

fn attachment(socket: &Server, name: &str) -> Result<Stream> {
    let mut times = Vec::with_capacity(32);
    for _ in 0..32 {
        let start = Instant::now();
        let viewer = watch(socket, name)?;
        times.push(start.elapsed());
        drop(viewer);
    }
    times.sort_unstable();
    println!(
        "attach to first screen n=32 median {:?} p95 {:?}",
        times[16], times[30]
    );
    watch(socket, name)
}

fn main() -> Result<()> {
    if env::args().nth(1).as_deref() == Some("--child") {
        return child();
    }
    let socket = Server::start()?;
    let launched = socket
        .command()
        .args([
            "run",
            "--",
            "/bin/sh",
            "-ec",
            r#"stty raw -echo; exec "$0" --child"#,
        ])
        .arg(env::current_exe()?)
        .output()?;
    ensure!(
        launched.status.success(),
        "{}",
        String::from_utf8_lossy(&launched.stderr)
    );
    let name = str::from_utf8(&launched.stdout)?.trim();
    let mut stream = socket.connect()?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    Opening::bind(&mut stream, Address::Lookup.open(AttachMode::Plain, name))?;
    receive(&mut stream, b'!', 1)?;
    let _stalled_viewer = attachment(&socket, name)?;
    let mut samples = Vec::with_capacity(ECHOES);
    for _ in 0..ECHOES {
        let start = Instant::now();
        Input::Bytes(vec![b'x']).write(&mut stream)?;
        receive(&mut stream, b'x', 1)?;
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    println!(
        "echo median {:?} p95 {:?}",
        samples[ECHOES / 2],
        samples[(95 * ECHOES).div_ceil(100) - 1]
    );
    let paste = Input::clipboard("x".repeat(PASTE), Some(false))?;
    let start = Instant::now();
    paste.write(&mut stream)?;
    receive(&mut stream, b'!', 1)?;
    println!("paste {PASTE} bytes {:?}", start.elapsed());
    for value in [0, b'a'] {
        let start = Instant::now();
        Input::Bytes(vec![b'x']).write(&mut stream)?;
        receive(&mut stream, value, CHUNKS * BLOCK)?;
        println!(
            "output {value:#04x} {} bytes {:?}",
            CHUNKS * BLOCK,
            start.elapsed()
        );
    }
    Ok(())
}

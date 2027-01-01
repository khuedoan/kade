use crate::desktop::Rig;
use crate::fixture::{self, Process};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::BlockId;
use kade_protocol::api::window::WindowView;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{env, thread};

pub(super) fn exercise(rig: &Rig, window: u64) -> Result<()> {
    let d = &rig.display;
    let video = env::var_os("KADE_DEMO_VIDEO")
        .map(|path| record(rig, Path::new(&path)))
        .transpose()?;

    d.keys(&["alt+z"])?;
    let copy = rig.path("copy");
    rig.cmd(&format!(
        "printf '\\033[2J\\033[Hcopy beacon\\r\\n'; \
                       IFS= read -r selection; printf '%s' \"$selection\" > {}",
        fixture::shell_path(&copy)
    ))?;
    thread::sleep(Duration::from_millis(400));

    d.move_pointer(window, 9, 12)?;
    d.press()?;
    let moved = d.move_pointer(window, 97, 12);
    d.release()?;
    moved?;

    d.keys(&["ctrl+shift+c"])?;
    rig.screenshot(Some(window), "terminal-selection.png")?;
    d.keys(&["ctrl+shift+v", "Return"])?;
    ensure!(fixture::nonempty(&copy, "terminal selection is pasted")? == "copy beacon");

    let keyboard_copy = rig.path("keyboard-copy");
    rig.cmd(&format!(
        "printf '\\033[2J\\033[HKEYBOARD'; \
         IFS= read -r selection; printf '%s' \"$selection\" > {}",
        fixture::shell_path(&keyboard_copy)
    ))?;
    thread::sleep(Duration::from_millis(400));

    d.keys(&["alt+y", "Home", "v"])?;
    d.keys(&["Right"; 7])?;
    rig.screenshot(Some(window), "terminal-copy-mode.png")?;
    d.keys(&["y", "ctrl+shift+v", "Return"])?;
    ensure!(fixture::nonempty(&keyboard_copy, "keyboard selection is pasted")? == "KEYBOARD");

    rig.cmd("printf '\\033[2J\\033[HAB12\\r\\nCD34'; IFS= read -r ignored")?;
    thread::sleep(Duration::from_millis(200));
    d.keys(&["alt+y", "Home", "ctrl+v", "Up", "Right", "y"])?;
    ensure!(
        d.read_clipboard()? == "AB\nCD",
        "block copy keeps the selected columns"
    );

    d.keys(&["alt+y", "shift+v", "Up", "y"])?;
    ensure!(
        d.read_clipboard()? == "AB12\nCD34",
        "line copy covers both rows"
    );
    d.keys(&["ctrl+c"])?;

    let matched = rig.path("match");
    rig.cmd(&format!(
        "printf 'search_l%s\\r\\n' ighthouse; seq 1 90; printf 'search_l%s\\r\\n' ighthouse; \
        IFS= read -r match; printf '%s' \"$match\" > {}",
        fixture::shell_path(&matched)
    ))?;

    rig.find_text(window, "search_lighthouse")?;
    rig.screenshot(Some(window), "terminal-find.png")?;
    d.keys(&["Escape", "ctrl+shift+c", "ctrl+shift+v", "Return"])?;
    ensure!(
        fixture::nonempty(&matched, "terminal search selects the match")? == "search_lighthouse"
    );

    let copied = rig.path("copied-block-id");
    rig.cmd(&format!(
        "IFS= read -r copied; printf '%s %s\\n' \"$KADE_BLOCK\" \"$copied\" > {}",
        fixture::shell_path(&copied)
    ))?;
    rig.palette("Copy block ID")?;
    fixture::wait("block ID reaches the clipboard", fixture::WAIT, || {
        Ok(d.read_clipboard()?.parse::<BlockId>().ok())
    })?;
    d.keys(&["ctrl+shift+v", "Return"])?;
    let copied = fixture::nonempty(&copied, "desktop pastes the block ID")?;
    let (expected, actual) = copied.trim().split_once(' ').context("Missing block ID")?;
    assert_eq!(expected, actual);
    println!("PASS · selection, clipboard, scrollback search, and block ID copy");

    if let Some(video) = video {
        video.finish()?;
    }

    let tab: WindowView = serde_json::from_str(&rig.cli(&["window", "new", "--no-session"])?)?;
    rig.cli(&["window", "rename", &tab.id.to_string(), "Host task"])?;
    let name = rig.terminal_name(tab.layout.blocks[0])?;
    let pid = fixture::wait("the new host tab starts its shell", fixture::WAIT, || {
        Ok(rig
            .terminals()?
            .into_iter()
            .find(|p| p.name == name)
            .map(|p| p.pid))
    })?;
    rig.pick_result(window, "alt+shift+w", "Host task")?;
    rig.expect_shell(pid, "host tab opens from standard picker")?;
    println!("PASS · tab appears in the picker after the client connects");

    Ok(())
}

struct Recording {
    stop: Arc<AtomicBool>,
    capture: Option<thread::JoinHandle<Result<()>>>,
    ffmpeg: Process,
}

impl Recording {
    fn join(&mut self) -> Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        self.capture
            .take()
            .context("Missing recording thread")?
            .join()
            .map_err(|_| anyhow::anyhow!("Recording thread panicked"))?
    }

    fn finish(mut self) -> Result<()> {
        self.join()?;
        self.ffmpeg.exited_cleanly()
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        if self.capture.is_some()
            && let Err(error) = self.join()
        {
            eprintln!("Cannot stop the recording. {error:#}");
        }
    }
}

fn record(rig: &Rig, path: &Path) -> Result<Recording> {
    use std::io::Write as _;

    let mut ffmpeg = Process::spawn(
        rig.display
            .cmd("ffmpeg")
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "image2pipe",
                "-framerate",
                "8",
                "-vcodec",
                "png",
                "-i",
                "-",
                "-c:v",
                "mpeg4",
                "-q:v",
                "4",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(path)
            .stdin(Stdio::piped()),
    )?;

    let mut pipe = ffmpeg.0.stdin.take().context("Missing recording pipe")?;
    let env = rig.display.env.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);

    let capture = thread::spawn(move || {
        while !stopped.load(Ordering::Relaxed) {
            let started = Instant::now();
            pipe.write_all(&fixture::output(fixture::command(&env, "grim").arg("-"))?)?;
            thread::sleep(Duration::from_millis(125).saturating_sub(started.elapsed()));
        }

        Ok(())
    });

    Ok(Recording {
        stop,
        capture: Some(capture),
        ffmpeg,
    })
}

//! Drive a local terminal from inside the window without injecting system input.

#[cfg(target_os = "macos")]
use crate::delivery::{self, Expected};
#[cfg(feature = "frame-trace")]
use crate::ui_trace;
use anyhow::{Result, ensure};
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(feature = "frame-trace")]
use std::process::Child;

fn configure(home: &Path, config: &Path) -> Result<PathBuf> {
    let work = home.join("work files");
    fs::create_dir(&work)?;
    fs::create_dir_all(config)?;
    fs::write(
        config.join("config.lua"),
        format!(
            r#"return {{
    terminal = {{
        initial_directory = "{}",
        startup_command = {{"/bin/sh", "-ec", [[
            test -t 0
            test -t 1
            test . -ef "$HOME/work files"
            wait_for() {{
                i=0
                while [ ! -e "$1" ]; do
                    i=$((i+1))
                    if [ "$i" -gt 600 ]; then exit 0; fi
                    sleep 0.1
                done
            }}
            : > ready
            wait_for request
            set -- $(stty size)
            expected=$(printf '\033[8;%s;%st' "$1" "$2")
            printf %s "$expected" > expected
            stty raw -echo min 0 time 50
            printf '\033[18t'
            dd bs=1 count=${{#expected}} of=size 2>/dev/null
            printf '\033[2J\033[H\033[48;2;17;198;93m                 \033[0m'
            printf '\033[5;9H界e\314\201\033[6n'
            dd bs=1 count=7 of=cursor 2>/dev/null
            wait_for finish
        ]]}},
    }},
    workspace = {{last_tab_action = "close"}},
}}"#,
            work.display()
        ),
    )?;

    Ok(work)
}

fn check(work: &Path) -> Result<()> {
    ensure!(
        fs::read(work.join("size"))? == fs::read(work.join("expected"))?,
        "grid size"
    );

    ensure!(
        fs::read(work.join("cursor"))? == b"\x1b[5;12R",
        "cursor after a wide letter and a combining accent"
    );

    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_window_runs_a_local_command() -> Result<()> {
    use super::Rig;
    use crate::fixture;

    let rig = Rig::try_new()?;
    let work = configure(&rig.path(""), &rig.path("config/kade"))?;

    #[cfg(feature = "frame-trace")]
    {
        let trace = rig.path("trace");
        let mut command = rig.display.cmd(fixture::bin("kade-desktop")?);
        let (mut app, _) = rig.open_command(command.env(ui_trace::TRACE_PATH, &trace))?;
        drive(&mut app.0, &work, &trace, submitted_after)
    }

    #[cfg(not(feature = "frame-trace"))]
    {
        let (mut app, window) = rig.open(&[])?;
        fs::write(work.join("request"), "")?;
        fixture::until("local terminal output", || {
            rig.has_color(window, [17, 198, 93], 500)
        })?;

        fs::write(work.join("finish"), "")?;
        app.exited_cleanly()?;
        check(&work)
    }
}

#[cfg(all(target_os = "linux", feature = "frame-trace"))]
fn submitted_after(trace: &Path, after: u64) -> Result<bool> {
    use ui_trace::Event;

    let bytes = fs::read(trace)?;

    for line in bytes
        .split_inclusive(|byte| *byte == b'\n')
        .filter(|line| line.ends_with(b"\n"))
    {
        let event = serde_json::from_slice(line)?;

        if let Event::Submitted { start, end } = event
            && after <= start
            && start <= end
        {
            return Ok(true);
        }
    }

    Ok(false)
}

#[cfg(feature = "frame-trace")]
fn drive(
    app: &mut Child,
    work: &Path,
    trace: &Path,
    observed: impl Fn(&Path, u64) -> Result<bool>,
) -> Result<()> {
    use std::thread;
    use std::time::{Duration, Instant};

    let deadline = Instant::now() + Duration::from_secs(45);
    #[cfg(target_os = "macos")]
    let pid = app.id().try_into()?;
    let mut wait = |what: &str| {
        ensure!(Instant::now() < deadline, "Timed out waiting for {what}");
        thread::sleep(Duration::from_millis(50));
        app.try_wait().map_err(Into::into)
    };

    let mut after = 0;
    for (marker, signal, frame) in [
        ("ready", "request", "the first frame submission"),
        ("cursor", "finish", "the terminal update after the request"),
    ] {
        while !work.join(marker).is_file() {
            ensure!(wait(marker)?.is_none(), "Kade exited before {marker}");
        }

        while !observed(trace, after)? {
            ensure!(wait(frame)?.is_none(), "Kade exited before {frame}");
        }

        after = ui_trace::monotonic_nanos()?;
        fs::write(work.join(signal), "")?;
    }

    #[cfg(target_os = "macos")]
    {
        use anyhow::Context as _;
        use objc2_app_kit::NSRunningApplication;

        let windows = work
            .parent()
            .context("Missing test home")?
            .join("data/kade/hosts/open-hosts.json");
        loop {
            ensure!(
                wait("last window close")?.is_none(),
                "Kade quit on last window close"
            );
            if let Ok(bytes) = fs::read(&windows)
                && serde_json::from_slice::<serde_json::Value>(&bytes)?["closed"].is_object()
            {
                break;
            }
        }
        let running = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            .context("Cannot find the test app")?;
        ensure!(running.terminate(), "Cannot quit the test app");
    }

    loop {
        if let Some(status) = wait("app exit")? {
            ensure!(status.success(), "Kade exited with {status}");
            return check(work);
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "opens a native macOS window with just test-window"]
fn desktop_window_runs_a_local_command() -> Result<()> {
    native_window(WindowTest::LocalCommand)
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a visible macOS 14+ window and a working display link"]
fn deferred_final_frame_reaches_the_screen_without_input() -> Result<()> {
    native_window(WindowTest::DelayRequest)
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires a visible macOS 14+ window and a working display link"]
fn prefetched_final_frame_reaches_the_screen_without_input() -> Result<()> {
    native_window(WindowTest::DelayPrefetch)
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
enum WindowTest {
    LocalCommand,
    DelayRequest,
    DelayPrefetch,
}

#[cfg(target_os = "macos")]
fn native_window(case: WindowTest) -> Result<()> {
    use anyhow::Context as _;
    use std::process::Command;

    let temp = tempfile::Builder::new()
        .prefix("kade-window-")
        .tempdir_in("/tmp")?;
    let home = temp.path().canonicalize()?;
    let work = configure(&home, &home.join(".config/kade"))?;
    let trace = home.join("trace");

    let desktop = Path::new(env!("CARGO_BIN_EXE_kade-desktop"));
    let mut command = Command::new(desktop);
    command.env_remove("GPUI_METAL_ACQUISITION");
    command.env_remove("KADE_UI_METAL_TEST_DELAY_MS");
    let expected = match case {
        WindowTest::LocalCommand => Expected::Visible,
        WindowTest::DelayRequest => {
            command.env("GPUI_METAL_ACQUISITION", "on-demand");
            Expected::AfterDeferral
        }
        WindowTest::DelayPrefetch => {
            command.env("GPUI_METAL_ACQUISITION", "background");
            Expected::AfterDeferral
        }
    };
    if expected == Expected::AfterDeferral {
        command.env("KADE_UI_METAL_TEST_DELAY_MS", "35");
    }

    let mut app = command
        .current_dir(&home)
        .env_remove("XDG_CONFIG_HOME")
        .env("XDG_DATA_HOME", home.join("data"))
        .env_remove("XDG_STATE_HOME")
        .env_remove("XDG_RUNTIME_DIR")
        .env_remove("KADE_SOCKET")
        .env("HOME", &home)
        .env("CFFIXED_USER_HOME", &home)
        .env("KADE_IDENTITY_FILE", home.join("client.key"))
        .env(ui_trace::TRACE_PATH, &trace)
        .env("KADE_UI_SCENE_MARKER", "1")
        .env("KADE_UI_METAL_PROBE", "223,25,640,136,11c65d")
        .spawn()?;

    let result = drive(&mut app, &work, &trace, |path, request| {
        delivery::confirmed(path, request, expected)
    })
    .with_context(|| delivery::diagnostics(&trace));
    if result.is_err() && app.try_wait()?.is_none() {
        app.kill()?;
        app.wait()?;
    }

    let stop = Command::new(desktop.with_file_name("kade"))
        .env_clear()
        .current_dir(&home)
        .env("HOME", &home)
        .env("KADE_SOCKET", home.join(".local/state/kade/run/tty.sock"))
        .args(["server", "stop"])
        .status();
    result?;
    ensure!(stop?.success(), "Cannot stop the private test host");
    Ok(())
}

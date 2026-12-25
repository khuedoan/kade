use super::Rig;
use super::accessibility::center;
use crate::fixture::{self, Process};
use anyhow::{Result, ensure};
use kade_transport::iroh::address;
use nix::unistd::Pid;
use std::fs::{self, File};
use std::thread;
use std::time::Duration;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_pairing() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;

    let (mut publisher, ticket) = invitation(&rig)?;
    let pid = rig.pair(&publisher, ticket.trim())?;
    rig.forget_saved_host(&publisher, pid)?;
    publisher.stop()?;

    println!(
        "PASS · pairing, offline host selection, and forgetting a host while its shell stays live"
    );

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_revokes_device_access() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let cli = fixture::bin("kade")?;
    let owner = || {
        let mut command = rig.display.cmd(&cli);
        command.arg("peer");
        command
    };
    let peer = || rig.publisher(&rig.session_dir());
    let id = fixture::text(peer()?.arg("id"))?;
    let file = rig.path("invitation");
    let mut publisher = Process::spawn(
        owner()
            .args(["serve", "--session-dir"])
            .arg(rig.session_dir())
            .args(["--direct-only", "--pair-qr"])
            .stdout(File::create(&file)?)
            .stderr(File::create(rig.path("publisher.log"))?),
    )?;
    let invitation = fixture::nonempty(&file, "direct invitation")?;
    fixture::feed(peer()?.args(["api", "catalog"]), invitation.as_bytes())?;
    let public = address::ticket(&address::parse_ticket(invitation.trim())?)?;
    let catalog = || fixture::feed(peer()?.args(["api", "catalog"]), public.as_bytes());
    let devices = || fixture::text(owner().arg("devices"));
    ensure!(
        devices()?.trim() == id.trim(),
        "The host did not save the new device"
    );
    let (_app, _) = rig.open_host()?;
    rig.palette("Paired devices")?;
    rig.accessible(&[id.trim(), "description", "Revoke access…"])?;
    rig.display.keys(&["Return"])?;
    rig.accessible(&["Revoke access"])?;
    rig.display.keys(&["Escape"])?;
    ensure!(devices()?.trim() == id.trim(), "Cancel removed the device");
    catalog()?;
    rig.palette("Paired devices")?;
    rig.accessible(&[id.trim(), "description", "Revoke access…"])?;
    rig.display.keys(&["Return"])?;
    rig.accessible(&["Revoke access"])?;
    rig.display.keys(&["Down", "Return"])?;
    fixture::until("the host removed the device", || {
        Ok(devices()?.trim().is_empty())
    })?;
    fixture::until("the host denied the removed device", || {
        ensure!(publisher.0.try_wait()?.is_none(), "Publisher stopped");
        Ok(catalog().is_err_and(|error| error.to_string().contains("device not allowed")))
    })
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_reopens_a_saved_host_after_access_returns() -> Result<()> {
    use std::net::UdpSocket;

    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let port = UdpSocket::bind("127.0.0.1:0")?
        .local_addr()?
        .port()
        .to_string();
    let code = rig.path("saved-host-invitation");
    let mut publisher = Process::spawn(
        rig.publisher(&rig.session_dir())?
            .args([
                "serve",
                "--direct-only",
                "--port",
                &port,
                "--pair-qr",
                "--session-dir",
            ])
            .arg(rig.session_dir())
            .stdout(File::create(&code)?)
            .stderr(File::create(rig.path("publisher.log"))?),
    )?;

    let code = fixture::nonempty(&code, "direct invitation")?;
    let cli = fixture::bin("kade")?;
    fixture::feed(
        rig.display.cmd(&cli).args(["peer", "api", "catalog"]),
        code.as_bytes(),
    )?;
    let ticket = address::ticket(&address::parse_ticket(code.trim())?)?;
    rig.save_host("Build machine", &ticket)?;

    let (_app, window) = rig.open(&["--local"])?;
    let open = || -> Result<()> {
        rig.remote_hosts()?;
        rig.accessible(&["Build machine", "press"])?;
        rig.expect_remote(window)
    };
    open()?;
    let shell = rig.shell_pid("the saved machine opens")?;

    let client = rig.peer_id()?;
    fixture::text(
        rig.publisher(&rig.session_dir())?
            .args(["revoke", client.trim()]),
    )?;
    rig.accessible(&["Build machine · Pair again"])?;
    rig.switch_to_local(window)?;

    publisher.stop()?;
    let (_publisher, _) = rig.publish(&["--port", &port])?;
    open()?;
    rig.expect_shell(shell, "the saved machine reconnects to the original shell")
}

fn invitation(rig: &Rig) -> Result<(Process, String)> {
    let invitation = rig.path("invitation");
    let publisher = Process::spawn(
        rig.publisher(&rig.session_dir())?
            .args(["serve", "--session-dir"])
            .arg(rig.session_dir())
            .args(["--direct-only", "--pair-qr"])
            .stdout(File::create(&invitation)?)
            .stderr(File::create(rig.path("publisher.log"))?),
    )?;

    let ticket = fixture::nonempty(&invitation, "Iroh invitation")?;
    Ok((publisher, ticket))
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_pairing_scan_connects_without_enter() -> Result<()> {
    use std::ffi::OsStr;
    use std::os::unix::fs::PermissionsExt as _;
    use std::{env, iter};

    let rig = Rig::with_host()?;
    let (_publisher, ticket) = invitation(&rig)?;

    let qr = kade_desktop::invitation_qr(ticket.trim())?;
    let scale = 480 / (qr.len() + 8);
    let mut frame = vec![255_u8; 640 * 480];
    for (y, row) in qr.iter().enumerate() {
        for (x, dark) in row.iter().enumerate() {
            if *dark {
                for dy in 0..scale {
                    let offset = ((y + 4) * scale + dy) * 640 + (x + 4) * scale;
                    frame[offset..offset + scale].fill(0);
                }
            }
        }
    }
    fs::write(rig.path("frame"), frame)?;
    let camera = rig.path("ffmpeg");
    fs::write(&camera, "#!/bin/sh\ncat \"$HOME/frame\"\n")?;
    fs::set_permissions(camera, fs::Permissions::from_mode(0o700))?;
    let path = env::join_paths(
        iter::once(rig.path("")).chain(env::split_paths(&rig.display.env[OsStr::new("PATH")])),
    )?;
    let (_app, window) = rig.open_command(
        rig.display
            .cmd(fixture::bin("kade-desktop")?)
            .env("PATH", path),
    )?;
    rig.palette("Add a machine")?;
    rig.display.keys(&["ctrl+r"])?;
    rig.expect_remote(window)?;
    ensure!(rig.paired_devices()?.trim() == rig.peer_id()?.trim());
    Ok(())
}

impl Rig {
    fn paired_devices(&self) -> Result<String> {
        fixture::text(self.publisher(&self.session_dir())?.arg("devices"))
    }

    fn host_windows(&self) -> Result<Vec<u64>> {
        Ok(self
            .display
            .windows()?
            .into_iter()
            .filter(|window| {
                matches!(
                    window.name.as_deref(),
                    Some("Kade · Host 1" | "Kade · Build machine")
                )
            })
            .map(|window| window.id)
            .collect())
    }

    fn expect_remote(&self, window: u64) -> Result<()> {
        fixture::wait(
            "Iroh host in the original window",
            Duration::from_secs(25),
            || Ok((self.host_windows()? == [window]).then_some(())),
        )
    }

    fn switch_to_local(&self, id: u64) -> Result<()> {
        self.palette("Previous host")?;
        fixture::until("the original window shows the local host", || {
            Ok(self.display.windows()?.iter().any(|window| {
                window.id == id && window.name.as_deref() == Some("Kade · This computer")
            }))
        })
    }

    fn disconnect(&self, app: &mut Process, pid: Pid) -> Result<()> {
        self.palette("Disconnect host")?;
        fixture::until("remote host disconnects", || {
            Ok(self.host_windows()?.is_empty() && self.viewers()?.get(&pid) == Some(&0))
        })?;

        self.display.keys(&["alt+F4"])?;
        app.exited_cleanly()?;
        fixture::until("shell survives a normal window exit", || {
            Ok(self.viewers()?.get(&pid) == Some(&0))
        })
    }

    fn pair(&self, publisher: &Process, invitation: &str) -> Result<Pid> {
        let d = &self.display;
        let (mut app, window) = self.open(&[])?;

        let paste = |ticket: &str| -> Result<()> {
            d.write_clipboard(ticket)?;
            d.keys(&["ctrl+v"])
        };

        self.palette("Add a machine")?;
        let button = || center(self, "Connect", "Connect");
        let position = button()?;
        self.cmd("kade1.invalid-test-ticket")?;
        self.accessible(&["Check the host public key or pairing invitation."])?;
        self.accessible(&["Connect", "description", "Unavailable"])?;
        assert_eq!(button()?, position);
        ensure!(
            self.host_windows()?.is_empty(),
            "Invalid ticket opened a window"
        );
        d.keys(&["ctrl+a"])?;

        for (kind, invalid) in [
            ("Oversized", "a".repeat(16385)),
            ("Multiline", format!("{invitation}\nnot another ticket")),
        ] {
            paste(invitation)?;
            d.keys(&["ctrl+a"])?;
            paste(&invalid)?;
            d.keys(&["Return"])?;
            self.accessible(&["Use a single line of text."])?;
            ensure!(
                self.paired_devices()?.trim().is_empty(),
                "{kind} replacement reused an invitation"
            );
        }

        paste(invitation)?;
        super::while_paused(publisher, || {
            d.keys(&["Return"])?;
            self.accessible(&["Connect", "description", "Press Escape to cancel"])?;
            self.accessible(&["Connecting…"])?;
            assert_eq!(button()?, position);
            d.keys(&["Escape"])
        })?;
        thread::sleep(Duration::from_secs(1));
        ensure!(
            self.host_windows()?.is_empty() && self.paired_devices()?.trim().is_empty(),
            "Cancelled pairing granted access"
        );

        self.palette("Add a machine")?;
        paste(&format!("\n{invitation}\r\n"))?;
        assert_eq!(button()?, position);
        self.screenshot(Some(window), "host-pairing.png")?;
        d.keys(&["Return"])?;
        self.expect_remote(window)?;
        let pid = self.shell_pid("paired window accepts input")?;
        assert_eq!(self.viewers()?.get(&pid), Some(&1));

        self.switch_to_local(window)?;
        self.palette("Add a machine")?;
        paste(invitation)?;
        d.keys(&["Return"])?;
        self.expect_remote(window)?;
        self.expect_shell(pid, "reopened window accepts input")?;
        ensure!(self.paired_devices()?.trim() == self.peer_id()?.trim());

        d.keys(&["alt+F4"])?;
        app.exited_cleanly()?;
        fixture::until("closing the desktop releases its viewer", || {
            Ok(self.viewers()?.get(&pid) == Some(&0))
        })?;
        let (mut restored, window) = self.open(&[])?;
        self.expect_remote(window)?;
        self.expect_shell(pid, "restored active machine receives input")?;
        assert_eq!(self.viewers()?.get(&pid), Some(&1));
        self.switch_to_local(window)?;
        d.keys(&["alt+F4"])?;
        restored.exited_cleanly()?;
        fixture::until(
            "switching back to the local machine releases the remote viewer",
            || Ok(self.viewers()?.get(&pid) == Some(&0)),
        )?;

        let (mut reopened, window) = self.open(&[])?;
        self.cli(&[
            "send",
            "--submit",
            "main",
            r"printf '\033]7501;state=working:app=RemoteCheck:progress=60\007'",
        ])?;
        self.palette("Toggle Activity sidebar")?;
        self.accessible(&["RemoteCheck"])?;
        assert_eq!(self.viewers()?.get(&pid), Some(&0));
        self.palette("Toggle Activity sidebar")?;
        self.palette("Next host")?;
        self.expect_remote(window)?;
        self.expect_shell(pid, "restored machine receives input")?;
        assert_eq!(self.viewers()?.get(&pid), Some(&1));
        self.disconnect(&mut reopened, pid)?;
        Ok(pid)
    }

    fn forget_saved_host(&self, publisher: &Process, pid: Pid) -> Result<()> {
        use anyhow::Context as _;

        let tickets = super::collect_files(&self.path("data"), "host")?;
        ensure!(tickets.len() == 1, "Expected one saved host");
        let saved = fs::read_to_string(&tickets[0])?;
        let mut lines = saved.lines();
        let ticket = lines.next().context("Missing saved ticket")?;
        let label = lines.next().context("Missing saved host name")?;
        ensure!(ticket.starts_with("kade1.") && label == "Build machine");

        let address = address::parse_ticket(ticket)?;
        ensure!(
            address::ticket(&address)? == ticket,
            "Saved ticket contains pairing credentials"
        );

        self.write_config(
            r#"return {actions={["Build machine report"]=function() return {send="report"} end}}"#,
        )?;

        let (mut app, window) = self.open(&[])?;
        let d = &self.display;
        super::while_paused(publisher, || {
            d.keys(&["alt+p"])?;
            self.filter_picker(window, label)?;
            self.accessible(&["Build machine report"])?;
            self.accessible(&[label, "press"])?;
            self.accessible(&["Connecting…", "without", "Build machine report"])?;
            d.keys(&["Escape"])
        })?;

        self.remote_hosts()?;
        self.filter_picker(window, label)?;
        self.accessible(&[label, "description", "Open machine"])?;
        self.screenshot(Some(window), "remote-hosts.png")?;
        d.keys(&["Return"])?;
        self.expect_remote(window)?;
        self.expect_shell(pid, "saved host accepts input")?;
        self.paste_paired_image()?;

        super::while_paused(publisher, || {
            self.switch_to_local(window)?;
            self.pick_result(window, "alt+p", label)?;
            fixture::wait(
                "selecting an open host does not wait for the network",
                Duration::from_secs(3),
                || Ok((self.host_windows()? == [window]).then_some(())),
            )
        })?;

        self.switch_to_local(window)?;
        self.forget_picker(window, label)?;
        self.accessible(&[label, "description", "Forget on this device"])?;
        self.screenshot(Some(window), "forget-address.png")?;
        d.keys(&["Return"])?;
        if let Err(error) = fixture::until("forget removes only the saved address", || {
            Ok(!tickets[0].exists())
        }) {
            self.screenshot(Some(window), "forget-failed.png")?;
            return Err(error);
        }

        ensure!(self.paired_devices()?.trim() == self.peer_id()?.trim());
        d.keys(&["Escape"])?;
        self.palette("Next host")?;
        self.expect_remote(window)?;
        self.expect_shell(pid, "forget preserves the open shell")?;
        self.disconnect(&mut app, pid)
    }

    fn paste_paired_image(&self) -> Result<()> {
        let d = &self.display;
        let one_pixel_png = super::image_paste::image_bytes()?;
        let uploaded = self.path("clipboard-pasted-path");
        self.cmd(&format!(
            "note_image() {{ printf '%s' \"$1\" > {}; }}",
            fixture::shell_path(&uploaded)
        ))?;

        d.type_text("note_image ", 4)?;
        d.write_clipboard_bytes("image/png", &one_pixel_png)?;
        d.keys(&["ctrl+shift+v"])?;
        fixture::until(
            "terminal receives the uploaded clipboard image path",
            || Ok(self.cli(&["capture", "main"])?.contains("Clipboard.png")),
        )?;

        d.keys(&["Return"])?;
        let uploaded =
            fixture::nonempty(&uploaded, "shell executes the command with the image path")?;
        ensure!(fs::read(uploaded)? == one_pixel_png);

        Ok(())
    }
}

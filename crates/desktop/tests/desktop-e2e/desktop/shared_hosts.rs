use super::Rig;
use crate::fixture::{self, Process};
use anyhow::{Context as _, Result, bail, ensure};
use kade_protocol::shared::{HostEdit, HostEntry, Request, Response};
use kade_transport::iroh::address;
use nix::unistd::Pid;
use std::fs;
use std::io::Write as _;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};

const HOME: &str = "data/kade/hosts/home";

fn private_record(path: &Path, record: &str) -> Result<()> {
    kade_paths::replace_private(path, |file| file.write_all(record.as_bytes()))?;
    Ok(())
}

#[derive(serde::Deserialize)]
struct Cache {
    entries: Vec<HostEntry>,
    edits: Vec<HostEdit>,
}

fn connect(rig: &Rig, ticket: &str) -> Result<(Process, u64, Pid)> {
    let (app, window) = rig.open(&["--iroh", ticket])?;
    let shell = rig.shell_pid("device connects to home")?;
    rig.palette("Use current host as home")?;
    fixture::until("the device saves its home", || Ok(rig.path(HOME).is_file()))?;

    Ok((app, window, shell))
}

fn shared(rig: &Rig, ticket: &str, request: &Request) -> Result<Response> {
    let bytes = fixture::feed(
        rig.display
            .cmd(fixture::bin("kade")?)
            .args(["peer", "shared"])
            .arg(serde_json::to_string(request)?),
        ticket.as_bytes(),
    )?;

    Ok(serde_json::from_slice(&bytes)?)
}

impl Rig {
    pub(super) fn save_host(&self, label: &str, ticket: &str) -> Result<PathBuf> {
        let hosts = self.path("data/kade/hosts");
        kade_paths::private_directory(&hosts)?;

        let ticket = ticket.trim();
        let id = address::public_id(ticket)?;
        let path = hosts.join(format!("{id}.host"));
        private_record(&path, &format!("{ticket}\n{label}"))?;
        Ok(path)
    }
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_saved_host_pickers_distinguish_matching_names() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let peer = Rig::with_host()?;
    let (_first, a) = rig.publish(&[])?;
    let (_second, b) = peer.publish(&[])?;

    for ticket in [&a, &b] {
        rig.save_host("Builder", ticket)?;
    }

    let (_app, window) = rig.open(&["--local"])?;
    let check = |scope: &str, image| -> Result<()> {
        for ticket in [&a, &b] {
            let id = address::public_id(ticket.trim())?;
            rig.accessible(&["Builder", "description", &format!("{id:.8} · {scope}")])?;
        }

        rig.screenshot(Some(window), image)?;
        rig.display.keys(&["Escape"])
    };

    rig.remote_hosts()?;
    check("Open machine", "matching-hosts-open.png")?;
    rig.forget_picker(window, "Builder")?;
    check("Forget on this device", "matching-hosts-forget.png")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_closing_the_picker_commits_a_pending_removal() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let (_home, ticket) = rig.publish(&[])?;
    let saved = rig.save_host("Spare", &ticket)?;
    let (_app, window) = rig.open(&["--local"])?;

    rig.forget_picker(window, "Spare")?;
    let lock = kade_paths::wait_for_lock(&rig.path("data/kade/hosts/.lock"))?;
    rig.accessible(&["Spare", "press"])?;
    rig.accessible(&["Loading machines…"])?;
    rig.display.keys(&["Escape"])?;
    rig.accessible(&["Pane actions", "without", "Select a machine to forget…"])?;

    rig.remote_hosts()?;
    rig.accessible(&["Loading machines…", "without", "Spare"])?;
    drop(lock);
    fixture::until("closing the picker preserves the removal", || {
        Ok(!saved.try_exists()?)
    })?;
    rig.accessible(&["Find a machine…", "without", "Spare"])
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_saved_host_error_survives_home_refresh() -> Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    use std::os::unix::net::UnixListener;

    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let (_home, ticket) = rig.publish(&[])?;

    let dir = rig.path("offline");
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let listener = UnixListener::bind(dir.join("tty.sock"))?;
    let (_publisher, offline) = rig.publish_at(&dir, &[])?;
    drop(listener);
    rig.save_host("Offline", &offline)?;
    private_record(&rig.path(HOME), ticket.trim())?;

    let (_app, _) = rig.open(&["--local"])?;
    let lock = kade_paths::wait_for_lock(&rig.path("data/kade/hosts/.sync-lock"))?;
    rig.remote_hosts()?;
    rig.accessible(&["Offline", "press"])?;
    let error = "Host could not open the requested service";
    rig.accessible(&[error])?;

    rig.save_host("Home", &ticket)?;
    drop(lock);
    rig.accessible(&["Home"])?;
    rig.accessible(&[error])
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_shared_hosts() -> Result<()> {
    let first = Rig::with_host()?;
    let mut second = Rig::try_new()?;
    second.start_named_host(None, "Destination")?;
    let _services = second.enable_accessibility()?;

    let first_id = first.peer_id()?;
    let second_id = second.peer_id()?;
    let port = UdpSocket::bind("127.0.0.1:0")?
        .local_addr()?
        .port()
        .to_string();
    let publish_home = || first.publish(&["--allow", second_id.trim(), "--port", &port]);
    let (mut home, home_ticket) = publish_home()?;
    let (_destination_peer, destination) = second.publish(&["--allow", first_id.trim()])?;
    let home_ticket = home_ticket.trim();
    let destination = destination.trim();
    let destination_id = address::public_id(destination)?;

    let listed = || -> Result<bool> {
        let Response::Hosts(entries) = shared(&first, home_ticket, &Request::Hosts)? else {
            bail!("Expected a shared host list");
        };

        Ok(entries.iter().any(|entry| entry.id == destination_id))
    };

    let (_first_app, first_window, original) = connect(&first, home_ticket)?;
    let (_second_app, window, home_shell) = connect(&second, home_ticket)?;
    assert_eq!(home_shell, original);

    first.display.focus(first_window)?;
    first.palette("Add a machine")?;
    first.display.write_clipboard(destination)?;
    first.display.keys(&["ctrl+v", "Return"])?;
    let record = first.path(&format!("data/kade/hosts/{destination_id}.host"));
    fixture::until("the destination is saved locally", || Ok(record.is_file()))?;
    ensure!(!listed()?, "Pairing shared a host without permission");
    first.palette("Save machine to home")?;
    fixture::until("the destination appears on the home", listed)?;

    first.cmd(r"printf '\033]52;c;a2FkZQ==\007'")?;
    first.display.expect_clipboard("kade")?;
    first.expect_line("kade", || first.display.keys(&["ctrl+shift+v", "Return"]))?;

    first.cmd("printf '\\033[2J\\033[H\\033[48;2;73;160;96mfrom-remote\\033[0m\\r'; read line")?;
    fixture::until("the remote terminal displays the selection", || {
        Ok(first
            .pixels(first_window)?
            .pixels()
            .any(|p| p.0 == [73, 160, 96]))
    })?;
    first
        .display
        .keys(&["alt+y", "Home", "v", "End", "y", "Return"])?;
    first.display.expect_clipboard("from-remote")?;
    second.display.focus(window)?;

    let home_id = address::public_id(home_ticket)?;
    let cache = second.path(&format!("data/kade/hosts/shared-{home_id}.json"));
    second.remote_hosts()?;
    fixture::until("the same open picker receives the shared host", || {
        Ok(fs::read_to_string(&cache).is_ok_and(|data| data.contains(&destination_id)))
    })?;

    second.filter_picker(window, &destination_id[..12])?;
    second.display.keys(&["Return"])?;
    fixture::until("the shared host opens in place", || {
        at_destination(&second, window)
    })?;
    second.shell_pid("the second device opens the shared host")?;

    let local = second.path(&format!("data/kade/hosts/{destination_id}.host"));
    forget_local_copy(&second, window, destination, &cache, &local)?;
    ensure!(
        listed()?,
        "Forgetting an absent local address removed the shared host"
    );
    second.display.keys(&["Escape"])?;

    home.stop()?;
    fixture::until("home clients disconnect", || {
        Ok(first.viewers()?.get(&home_shell) == Some(&0))
    })?;

    first.cli(&["window", "new", "--focus", "--label", "While offline"])?;
    forget_offline(
        &second,
        window,
        home_ticket,
        &destination_id,
        &cache,
        &local,
    )?;

    private_record(&second.path(HOME), home_ticket)?;
    let (_home, _) = publish_home()?;
    fixture::until("the home applies the offline removal", || {
        second.display.keys(&["Escape"])?;
        second.palette("Manage machines")?;
        Ok(!listed()?)
    })?;

    second.display.keys(&["Escape"])?;
    ensure!(at_destination(&second, window)?);
    assert_eq!(first.viewers()?.get(&home_shell), Some(&0));
    second.palette("Previous host")?;
    second.expect_shell(
        home_shell,
        "an earlier focus request has no effect after reconnect",
    )?;
    assert_eq!(first.viewers()?.get(&home_shell), Some(&1));
    Ok(())
}

fn at_destination(rig: &Rig, window: u64) -> Result<bool> {
    Ok(rig
        .display
        .windows()?
        .iter()
        .any(|w| w.id == window && w.name.as_deref() == Some("Kade · Destination")))
}

fn forget_local_copy(
    second: &Rig,
    window: u64,
    destination: &str,
    cache: &Path,
    local: &Path,
) -> Result<()> {
    private_record(local, &format!("{destination}\nLocal copy"))?;
    let modified = || -> Result<_> { Ok(fs::metadata(cache)?.modified()?) };
    let initial = modified()?;

    second.forget_picker(window, "Local copy")?;
    fixture::until("local copy is selected after sync", || {
        Ok(modified()? != initial && second.picker_has_selection(window, 70)?)
    })?;
    second.accessible(&["Local copy", "description", "Forget on this device"])?;

    fs::rename(local, second.path("removed-local-ticket"))?;
    let loaded = modified()?;
    second.display.keys(&["Return"])?;
    fixture::until(
        "the host list refreshes after forgetting the local copy",
        || Ok(modified()? != loaded),
    )
}

fn forget_offline(
    second: &Rig,
    window: u64,
    home_ticket: &str,
    id: &str,
    cache: &Path,
    local: &Path,
) -> Result<()> {
    let alternate = address::parse_ticket(home_ticket)?.with_ip_addr(([127, 0, 0, 1], 1).into());
    let alternate = address::ticket(&alternate)?;
    ensure!(alternate != home_ticket);
    private_record(&second.path(HOME), &alternate)?;

    second.forget_picker(window, &id[..12])?;
    let entries = serde_json::from_slice::<Cache>(&fs::read(cache)?)?.entries;
    let host = entries
        .iter()
        .find(|host| host.id == id)
        .context("Cached host")?;
    second.accessible(&[&host.name, "description", "Forget on all devices"])?;
    second.screenshot(Some(window), "forget-shared-address.png")?;
    ensure!(
        at_destination(second, window)?,
        "Missing destination window"
    );

    second.display.keys(&["Return"])?;
    let edits = || -> Result<_> { Ok(serde_json::from_slice::<Cache>(&fs::read(cache)?)?.edits) };
    let removal = HostEdit::Forget { id: id.to_owned() };
    let pending = fixture::until("forget is queued while home is offline", || {
        Ok(edits()?.contains(&removal))
    });

    if let Err(error) = pending {
        second.screenshot(Some(window), "offline-host.png")?;
        let edits = edits()?.len();
        return Err(error.context(format!(
            "Local copy exists {}, offline edits {edits}, row selected {:?}",
            local.exists(),
            second.picker_has_selection(window, 70)
        )));
    }

    Ok(())
}

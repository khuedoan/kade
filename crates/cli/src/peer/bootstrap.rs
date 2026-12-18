use crate::publish::print_qr;
use anyhow::{Context as _, Result, ensure};
use kade_server::publisher::{self, InvitationMode, bootstrap};
use kade_transport::iroh::{EndpointId, runtime};
use kade_transport::policy::{DevicePolicy, Feature};
use std::io::{self, IsTerminal as _};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, thread};

fn command() -> Result<Command> {
    let mut cmd = Command::new(env::current_exe()?);
    cmd.env_remove("KADE_SOCKET")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd)
}

fn start(args: &[&str]) -> Result<Child> {
    let mut command = command()?;
    command.process_group(0);
    Ok(command.args(args).spawn()?)
}

fn ready() -> Result<bool> {
    Ok(command()?.args(["server", "check"]).status()?.success())
}

fn wait(child: &mut Child, deadline: Instant) -> Result<()> {
    ensure!(Instant::now() < deadline, "Timed out starting Kade");
    child.try_wait()?;
    thread::sleep(Duration::from_millis(100));
    Ok(())
}

pub(super) fn run(device: EndpointId) -> Result<()> {
    let address = publish(|dir| bootstrap::authorize(dir, device))?;
    println!("{address}");
    Ok(())
}

pub(super) fn serve(mode: bootstrap::Mode) -> Result<()> {
    let dir = kade_paths::workspace_dir().context("Cannot find the private workspace directory")?;
    #[cfg(target_os = "linux")]
    if matches!(mode, bootstrap::Mode::Managed { .. }) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready()? {
            ensure!(
                Instant::now() < deadline,
                "Timed out waiting for the workspace service"
            );
            thread::sleep(Duration::from_millis(100));
        }
        return Ok(runtime()?.block_on(bootstrap::serve(dir, mode, notify_ready))?);
    }
    Ok(runtime()?.block_on(bootstrap::serve(dir, mode, || Ok(())))?)
}

#[cfg(target_os = "linux")]
fn notify_ready() -> io::Result<()> {
    use std::os::linux::net::SocketAddrExt as _;
    use std::os::unix::net::{SocketAddr, UnixDatagram};

    let path = env::var_os("NOTIFY_SOCKET").ok_or_else(|| {
        io::Error::other("The Kade publisher service has no systemd notification socket")
    })?;
    let socket = UnixDatagram::unbound()?;
    let address = match path.as_encoded_bytes().strip_prefix(b"@") {
        Some(name) => SocketAddr::from_abstract_name(name)?,
        None => SocketAddr::from_pathname(path)?,
    };
    socket.send_to_addr(b"READY=1", &address)?;
    Ok(())
}

pub(super) fn invite() -> Result<()> {
    let invitation = publish(bootstrap::invite)?;
    if io::stderr().is_terminal() {
        print_qr(&invitation, Some(InvitationMode::Automatic));
    }
    println!("{invitation}");
    Ok(())
}

fn publish(request: impl Fn(&Path) -> Result<Option<String>, publisher::Error>) -> Result<String> {
    DevicePolicy::load()?.require(Feature::Pairing)?;
    let dir = kade_paths::workspace_dir().context("Cannot find the private workspace directory")?;
    let deadline = Instant::now() + Duration::from_secs(10);
    if !ready()? {
        let mut host = start(&["host"])?;
        while !ready()? {
            wait(&mut host, deadline)?;
        }
    }
    if let Some(address) = request(&dir)? {
        return Ok(address);
    }
    let mut publisher = start(&["peer", "publisher"])?;
    loop {
        wait(&mut publisher, deadline)?;
        if let Some(address) = request(&dir)? {
            return Ok(address);
        }
    }
}

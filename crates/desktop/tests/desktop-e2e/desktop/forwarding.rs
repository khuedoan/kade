use super::{Rig, input};
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::net::UnixListener;
use std::path::Path;

fn copy_address(rig: &Rig) -> Result<SocketAddr> {
    rig.display.write_clipboard("no address")?;
    rig.display.keys(&["Return"])?;
    let local: SocketAddr = fixture::wait("the copied local listener address", WAIT, || {
        Ok(rig.display.read_clipboard()?.parse().ok())
    })?;
    ensure!(local.ip().is_loopback());
    Ok(local)
}

fn start(rig: &Rig, target: &str) -> Result<SocketAddr> {
    rig.palette("Forward TCP port or socket")?;
    rig.cmd(target)?;
    copy_address(rig)
}

fn stop(rig: &Rig, target: &str, address: SocketAddr) -> Result<()> {
    rig.palette("Forward TCP port or socket")?;
    rig.cmd(target)?;
    rig.display.keys(&["Down", "Return", "Escape"])?;
    fixture::until("the listener stopped", || {
        Ok(TcpStream::connect(address).is_err())
    })
}

fn exchange(browser: &mut TcpStream, mut service: impl Read + Write) -> Result<()> {
    browser.set_read_timeout(Some(WAIT))?;
    browser.write_all(b"from desktop")?;
    let mut message = [0; 12];
    service.read_exact(&mut message)?;
    ensure!(&message == b"from desktop");

    service.write_all(b"from service")?;
    browser.read_exact(&mut message)?;
    ensure!(&message == b"from service");

    Ok(())
}

pub(super) fn exchange_tcp(service: &TcpListener, local: SocketAddr) -> Result<()> {
    let mut browser = TcpStream::connect(local)?;
    ensure!(
        fixture::readable(service, 12000)?,
        "The host did not receive the connection"
    );

    let incoming = service.accept()?.0;
    incoming.set_read_timeout(Some(WAIT))?;
    exchange(&mut browser, incoming)
}

fn click_link(rig: &Rig, window: u64, opened: &Path, color: [u8; 3]) -> Result<String> {
    fixture::until("terminal link is visible", || {
        rig.has_color(window, color, 100)
    })?;

    let (x, y) = input::cell(&rig.pixels(window)?, color)?;
    rig.display.move_pointer(window, x, y)?;
    let text = rig
        .display
        .control_click(|| fixture::nonempty(opened, "the terminal link opened in the browser"))?;
    fs::remove_file(opened)?;

    Ok(text)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_platform_link_click_or_pane_drag() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let opened = rig.record_opens()?;
    let (_app, window) = rig.open(&["--local"])?;
    let display = &rig.display;
    display.resize(window, 1100, 700)?;
    let left = rig.shell_pid("left shell")?;

    rig.palette("Split pane right")?;
    let right = rig.shell_pid("linked shell")?;
    ensure!(left != right);

    let link = "https://example.invalid/report";
    rig.cmd(&format!(
        r"printf '\033[2J\033[H\033]8;;{link}\007\033[48;2;97;155;70mOpen report\033[0m\033]8;;\007\n'"
    ))?;
    let color = [97, 155, 70];
    fixture::until("the linked label is visible", || {
        rig.has_color(window, color, 100)
    })?;

    let (x, y) = input::cell(&rig.pixels(window)?, color)?;
    let sidebar = kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32;
    let area = display.geometry(window)?;
    let center = sidebar.midpoint(area.width);
    ensure!(x > center);

    display.move_pointer(window, x, y)?;
    display.platform_drag(false, || Ok(()))?;
    ensure!(fixture::nonempty(&opened, "platform click opens the link")? == link);
    fs::remove_file(&opened)?;

    display.platform_drag(false, || {
        display.move_pointer(window, x + 30, y + 45)?;
        display.move_pointer(window, x, y)
    })?;

    let target = sidebar.midpoint(center);
    display.platform_drag(false, || {
        display.move_pointer(window, x + 30, y + 45)?;
        display.move_pointer(window, target, area.height / 2)
    })?;
    fixture::until("the linked shell moved to the left", || {
        Ok(rig
            .pixels(window)?
            .enumerate_pixels()
            .any(|(col, _, pixel)| col < center && pixel.0 == color))
    })?;

    display.click()?;
    rig.expect_shell(right, "the same linked shell after the swap")?;
    ensure!(!opened.exists(), "Dragging a link opened the browser");

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_loopback_links_use_the_pane_host() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let opened = rig.record_opens()?;
    let service = TcpListener::bind(("127.0.0.1", 0))?;
    let host = service.local_addr()?;
    let port = host.port().to_string();
    let (mut local_app, window) = rig.open_host()?;
    let shell = rig.shell_pid("the linked terminal")?;
    ensure!(rig.cli(&["client", "list"])?.is_empty());

    let links = format!(
        r"printf '\033[2J\033[H\033[48;2;125;37;119mhttp://localhost:{port}/one?q=1#page\033[0m\n\033]8;;http://127.0.0.1:{port}/two?q=2#page\007\033[48;2;97;155;70mOpen reports\033[0m\033]8;;\007\n'"
    );
    rig.cli(&["send", "--submit", "main", &links])?;
    let plain = [125, 37, 119];
    let linked = [97, 155, 70];
    let local = click_link(&rig, window, &opened, plain)?;
    ensure!(
        local == format!("http://localhost:{port}/one?q=1#page"),
        "{local}"
    );

    local_app.stop()?;
    fixture::until("the local viewer detached", || {
        Ok(rig.viewers()?.get(&shell) == Some(&0))
    })?;

    let (_publisher, ticket) = rig.publish(&["--forward", &port])?;
    let (_app, window) = rig.open(&["--iroh", ticket.trim()])?;

    let mut listener = None;
    for (color, path) in [(plain, "/one?q=1#page"), (linked, "/two?q=2#page")] {
        let text = click_link(&rig, window, &opened, color)?;
        let url = url::Url::parse(&text)?;
        let local = SocketAddr::from(([127, 0, 0, 1], url.port().context("Missing local port")?));
        ensure!(
            text == format!("http://{local}{path}"),
            "Unexpected browser URL {text}"
        );
        ensure!(local != host, "The remote link bypassed the tunnel");
        ensure!(
            *listener.get_or_insert(local) == local,
            "The listener changed on a second click"
        );
        exchange_tcp(&service, local)?;
    }

    rig.expect_shell(shell, "terminal focus after opening both links")?;
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_host_windows_share_manual_forwards() -> Result<()> {
    let rig = Rig::with_host()?;
    let service = TcpListener::bind(("127.0.0.1", 0))?;
    let port = service.local_addr()?.port().to_string();
    let (_publisher, ticket) = rig.publish(&["--forward", &port])?;
    let (app, first) = rig.open(&["--iroh", ticket.trim()])?;
    let shell = rig.attached_shell()?;
    rig.expect_shell(shell, "first remote shell")?;
    rig.display.keys(&["alt+t"])?;
    ensure!(
        rig.shell_pid("hosted tab")? != shell,
        "The tab did not open"
    );
    let local = start(&rig, &port)?;
    exchange_tcp(&service, local)?;

    rig.palette("Open tab in new window")?;
    let second = super::navigation::other_window(&rig, first, app.0.id())?;
    rig.display.focus(second)?;
    ensure!(
        start(&rig, &port)? == local,
        "Another window created a second listener"
    );
    rig.display.focus(first)?;
    rig.display.keys(&["alt+F4"])?;
    fixture::until("first window closed", || {
        Ok(rig.display.windows()?.iter().all(|w| w.id != first))
    })?;
    rig.display.focus(second)?;
    exchange_tcp(&service, local)?;
    stop(&rig, &port, local)?;
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_manual_forwards() -> Result<()> {
    let rig = Rig::with_host()?;
    let tcp = TcpListener::bind(("127.0.0.1", 0))?;
    let port = tcp.local_addr()?.port().to_string();
    let path = rig.path("reports.sock");
    let socket = UnixListener::bind(&path)?;

    let (_publisher, ticket) = rig.publish(&[
        "--forward",
        &port,
        "--forward-socket",
        &format!("reports={}", path.display()),
    ])?;
    let (_app, _) = rig.open(&["--iroh", ticket.trim()])?;
    let main = rig.shell_pid("initial pane")?;

    let first = start(&rig, &port)?;
    exchange_tcp(&tcp, first)?;
    ensure!(
        start(&rig, &port)? == first,
        "Opening a target replaced its listener"
    );

    rig.create_empty_session("Private")?;
    rig.display.keys(&["Escape", "alt+t"])?;
    let second = rig.shell_pid("new shell in Private")?;
    ensure!(main != second);

    let reports = start(&rig, "reports")?;
    ensure!(reports != first);
    let mut reader = TcpStream::connect(reports)?;
    ensure!(fixture::readable(&socket, 12000)?);
    let incoming = socket.accept()?.0;
    incoming.set_read_timeout(Some(WAIT))?;
    exchange(&mut reader, incoming)?;

    rig.palette("Forward TCP port or socket")?;
    rig.display.keys(&["Down", "Down", "Return", "Return"])?;
    ensure!(
        copy_address(&rig)? == reports,
        "The session exposed another listener"
    );

    stop(&rig, "reports", reports)?;
    ensure!(TcpStream::connect(first).is_ok());
    stop(&rig, &port, first)?;
    rig.expect_shell(second, "the session retained focus")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_discovered_service() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let opened = rig.record_opens()?;

    let port_file = rig.path("listening");
    let service = format!(
        r#"python3 -c 'import socket,sys; s=socket.create_server(("127.0.0.1",0)); print(s.getsockname()[1],file=open(sys.argv[1],"w")); c,_=s.accept(); c.sendall(b"from main")' {}"#,
        fixture::shell_path(&port_file)
    );
    rig.cli(&["block", "rename", "main", "Orders API"])?;
    rig.cli(&["send", "--submit", "main", &service])?;
    let port = fixture::nonempty(&port_file, "main pane service")?;
    let port = port.trim();

    let (_publisher, ticket) = rig.publish(&["--forward", port])?;
    let (_app, window) = rig.open(&["--iroh", ticket.trim()])?;
    fixture::until("attached to the service pane", || {
        Ok(rig.viewers()?.values().any(|count| *count > 0))
    })?;

    rig.palette("Open a service in the browser")?;
    rig.display.type_text(port, 4)?;
    rig.accessible(&[&format!("http://127.0.0.1:{port}")])?;
    rig.screenshot(Some(window), "service-discovered.png")?;
    rig.display.keys(&["Return"])?;

    let url = url::Url::parse(&fixture::nonempty(&opened, "automatic forward URL")?)?;
    ensure!(url.host_str() == Some("127.0.0.1") && url.path() == "/");
    let address = url
        .socket_addrs(|| None)?
        .pop()
        .context("Missing address")?;
    ensure!(address.port().to_string() != port);

    let mut browser = TcpStream::connect(address)?;
    browser.set_read_timeout(Some(WAIT))?;
    let mut response = String::new();
    browser.read_to_string(&mut response)?;
    ensure!(response == "from main");
    drop(browser);

    rig.palette("Forward TCP port or socket")?;
    let row = format!("{address} → Host port {port} (automatic) · Orders API");
    rig.accessible(&[&row])?;
    rig.screenshot(Some(window), "service-automatic-forward.png")?;
    rig.display.type_text(&address.to_string(), 4)?;
    rig.accessible(&[&row])?;
    rig.display.keys(&["Escape"])?;

    let main = rig.shell_pid("the service returned to its shell")?;
    rig.display.keys(&["alt+t"])?;
    let next = rig.shell_pid("a second pane")?;
    ensure!(next != main);
    rig.cli(&["send", "--submit", "main", "exit"])?;
    fixture::until("the owning shell exited", || {
        Ok(!rig.viewers()?.contains_key(&main))
    })?;

    rig.palette("Forward TCP port or socket")?;
    rig.accessible(&["Remove abandoned forwards", "press"])?;

    rig.accessible(&["Enter a port or a host socket name"])?;
    rig.screenshot(Some(window), "service-forward-removed.png")?;
    rig.display.keys(&["Escape"])?;
    fixture::until("removed the abandoned forward", || {
        Ok(TcpStream::connect(address).is_err())
    })?;

    rig.expect_shell(next, "the next pane kept focus")?;
    Ok(())
}

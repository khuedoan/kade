use super::{Rig, forwarding};
use crate::fixture::{self, Process};
use anyhow::{Result, ensure};
use std::fs::{self, File};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, UNIX_EPOCH};

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_client_control() -> Result<()> {
    use anyhow::Context as _;

    let mut rig = Rig::try_new()?;
    rig.start_named_host(None, "Workstation")?;
    let id = fixture::text(rig.publisher(&rig.session_dir())?.arg("id"))?;
    let url = rig.record_opens()?;

    let service = TcpListener::bind(("127.0.0.1", 0))?;
    let port = service.local_addr()?.port();
    let (_publisher, ticket) = rig.publish(&["--forward", &port.to_string()])?;
    let (_app, window) = rig.open(&["--iroh", ticket.trim()])?;
    let main = rig.pane_shell("first pane")?;
    ensure!(rig.cli(&["client", "list"])?.is_empty());

    let config = rig.path("config/kade/config.lua");
    fs::create_dir_all(config.parent().unwrap())?;
    fs::write(
        &config,
        format!(
            "return {{workspace={{client_control={{['iroh:{}']='desk'}}}}}}",
            id.trim()
        ),
    )?;
    fixture::until("control registration", || {
        Ok(rig.cli(&["client", "list"])?.contains("desk"))
    })?;

    let unavailable = rig
        .cli(&["client", "do", "pane.minimize", "--client", "desk"])
        .expect_err("A docked pane cannot be minimized");
    ensure!(
        unavailable.to_string().contains("Command unavailable"),
        "The client must explain why it declined the command. {unavailable:#}"
    );

    check_prompts(&rig, window)?;

    rig.cli(&["client", "do", "window.new", "--client", "desk"])?;
    fixture::until("new tab opens on desktop", || {
        Ok(rig.viewers()?.values().filter(|count| **count > 0).count() >= 2)
    })?;
    let second = rig.pane_shell("new pane")?;
    assert_ne!(second.terminal, main.terminal);

    let tab = rig
        .host_tabs()?
        .into_iter()
        .find(|entry| entry.layout.blocks.contains(&second.block))
        .context("Missing new tab")?;

    rig.cli(&["client", "focus-block", &main.terminal])?;
    assert_eq!(rig.pane_shell("first pane again")?, main);

    rig.cli(&["client", "focus-window", &tab.id.to_string()])?;
    assert_eq!(rig.pane_shell("second pane again")?, second);
    check_file_transfer(&rig, &second.terminal)?;

    rig.cli(&["open", &format!("http://localhost:{port}/test?ok=yes")])?;
    let forwarded = url::Url::parse(&fixture::nonempty(&url, "forwarded URL")?)?;
    ensure!(forwarded.host_str() == Some("127.0.0.1") && forwarded.query() == Some("ok=yes"));
    let local = SocketAddr::from(([127, 0, 0, 1], forwarded.port().context("Missing port")?));
    forwarding::exchange_tcp(&service, local)?;
    fs::remove_file(&url)?;

    let callback = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?;
    let login = format!(
        "https://example.invalid/auth?redirect_uri=http%3A%2F%2F127.0.0.1%3A{}%2Fdone",
        callback.port()
    );
    rig.cli(&["open", &login])?;
    ensure!(fixture::nonempty(&url, "OAuth URL")? == login);
    ensure!(TcpListener::bind(callback).is_err());

    fs::write(&config, "return {")?;
    fixture::until(
        "invalid configuration revokes access and stops automatic forwards",
        || {
            Ok(rig.cli(&["client", "list"])?.is_empty()
                && TcpListener::bind(callback).is_ok()
                && TcpStream::connect(local).is_err())
        },
    )
}

fn check_prompts(rig: &Rig, window: u64) -> Result<()> {
    for (name, question, keys, expected) in [
        (
            "choose",
            "kade.ui.choose('Target', {'Linux','macOS'})",
            &["Down", "Return"][..],
            "macOS",
        ),
        (
            "input",
            "kade.ui.input('Label', 'desk')",
            &["Down", "Return", "a", "b", "Return"][..],
            "ab",
        ),
        (
            "rich-input",
            "kade.ui.input({title='Branch',value='main',placeholder='Branch name',confirm='Checkout'},'desk')",
            &["Down", "Return", "x", "Return"][..],
            "x",
        ),
        (
            "pick",
            "kade.ui.pick{title='Project',items={{id='api',title='Backend',subtitle='Release',detail='stable',icon='branch'},'Web'},value='sta',confirm='Open'}",
            &["Return"][..],
            "api",
        ),
        (
            "multiple",
            "kade.ui.pick{title='Build targets',items={{id='linux',title='Linux',subtitle='Workstation',detail='x86',icon='server',selected=true},{id='mac',title='macOS',subtitle='Laptop',icon='laptop'},'Other'},multiple=true,placeholder='Search targets',confirm='Build'}",
            &["l", "a", "Return", "ctrl+Return"][..],
            "linux,mac",
        ),
        (
            "other",
            "kade.ui.pick{title='Project',items={},allow_other=true}",
            &["Down", "Return", "x", "Return"][..],
            "typed x",
        ),
        (
            "large",
            "(function() local items={} for i=1,2000 do items[i]={id='target-'..i,selected=true} end local ids=kade.ui.pick{title='Targets',items=items,multiple=true} return #ids..' '..ids[2000] end)()",
            &["ctrl+Return"][..],
            "2000 target-2000",
        ),
        (
            "empty-selection",
            "(function() local ids=kade.ui.pick{title='Checks',items={'Build'},multiple=true} return #ids end)()",
            &["ctrl+Return"][..],
            "0",
        ),
        (
            "timeout",
            "kade.ui.pick{title='Release',items={'Tag'},timeout=1}",
            &[][..],
            "timeout",
        ),
        (
            "confirm",
            "kade.ui.confirm('Continue?')",
            &["Down", "Return"][..],
            "true",
        ),
        (
            "cancel",
            "kade.ui.confirm('Continue?')",
            &["Escape"][..],
            "cancelled",
        ),
    ] {
        rig.check_prompt(window, name, question, keys, expected)?;
    }

    Ok(())
}

impl Rig {
    pub(super) fn check_prompt(
        &self,
        window: u64,
        name: &str,
        question: &str,
        keys: &[&str],
        expected: &str,
    ) -> Result<()> {
        let path = self.path(name);
        let _script = Process::spawn(
            self.kade()?
                .args([
                    "lua",
                    "-e",
                    &format!("local v,err = {question}; if type(v)=='table' then print(v.text and 'typed '..v.text or table.concat(v,',')) else print(err or tostring(v)) end"),
                ])
                .stdout(File::create(&path)?),
        )?;

        fixture::until(&format!("the {name} prompt in window {window}"), || {
            let reply = fs::read_to_string(&path)?;
            ensure!(
                reply.is_empty(),
                "The {name} prompt returned {reply:?} before input"
            );
            self.picker_has_selection(window, 100)
        })
        .inspect_err(|_| {
            eprintln!(
                "Focused window {:?}, expected {window}",
                self.display.focused()
            );

            if let Err(error) = self.screenshot(None, &format!("prompt-{name}-failed.png")) {
                eprintln!("Could not capture the failed prompt. {error}");
            }
        })?;

        if name == "multiple" {
            self.screenshot(Some(window), "script-picker.png")?;
        }

        self.display.keys(keys)?;
        ensure!(
            fixture::nonempty(&path, name)?.trim() == expected,
            "Unexpected {name} reply. Expected {expected:?}, got {:?}",
            fs::read_to_string(&path)?
        );

        if keys.is_empty() {
            fixture::until("the deadline dismisses the picker", || {
                Ok(!self.picker_has_selection(window, 100)?)
            })?;
        }

        Ok(())
    }
}

fn check_file_transfer(rig: &Rig, terminal: &str) -> Result<()> {
    let source = rig.path("file's name.txt");
    fs::write(&source, "quoted file")?;
    let pasted = rig.path("pasted");
    rig.cmd(&format!(
        "record_path() {{ printf '%s' \"$1\" > {}; }}",
        fixture::shell_path(&pasted)
    ))?;
    rig.display.type_text("record_path ", 4)?;

    let uri = url::Url::from_file_path(&source).unwrap();
    rig.display
        .write_clipboard_bytes("text/uri-list", uri.as_str().as_bytes())?;
    let offers = fixture::text(rig.display.cmd("wl-paste").arg("--list-types"))?;
    ensure!(
        offers.lines().any(|mime| mime == "text/uri-list")
            && offers
                .lines()
                .any(|mime| mime == "text/plain;charset=utf-8"),
        "File paste requires both a file list and a text fallback. Got {offers:?}"
    );

    rig.display.keys(&["ctrl+shift+v", "Escape"])?;
    ensure!(!rig.cli(&["capture", terminal])?.contains("name.txt"));

    rig.display.keys(&["ctrl+shift+v", "ctrl+Return"])?;
    fixture::until("upload inserts a quoted file name", || {
        Ok(rig.cli(&["capture", terminal])?.contains("name.txt"))
    })?;

    rig.display.keys(&["Return"])?;
    let host_path = fixture::nonempty(&pasted, "host path")?;
    ensure!(
        source.to_str() != Some(&host_path) && fs::read_to_string(&host_path)? == "quoted file"
    );

    let older = UNIX_EPOCH + Duration::from_secs(3600);
    File::open(&host_path)?.set_times(fs::FileTimes::new().set_accessed(older))?;
    rig.cli(&["open", &host_path])?;
    fixture::until("desktop reads the host file", || {
        Ok(fs::metadata(&host_path)?.accessed()? > older)
    })?;
    rig.display.keys(&["Escape"])?;

    Ok(())
}

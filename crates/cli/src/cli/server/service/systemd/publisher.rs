use super::super::file::{self, Definition};
use super::super::{WriteDirectories, WriteLocation};
use super::{UNIT as WORKSPACE, check_fragment, environment, quote, systemctl, unit_definition};
use anyhow::{Context as _, Result, ensure};
use kade_server::publisher::{WriteGrant, WriteGrants};
use kade_transport::policy::{DevicePolicy, Feature};
use std::net::{Ipv4Addr, UdpSocket};
use std::num::NonZeroU16;
use std::path::{Path, absolute};
use std::{env, fs};

const UNIT: &str = "kade-workspace-publisher.service";
const MARKER: &str = "# Created by kade server install for workspace access";

pub(in crate::cli::server::service) fn enable(writes: WriteDirectories) -> Result<()> {
    let policy = DevicePolicy::load()?;
    policy.require(Feature::RemoteAccess)?;
    policy.require(Feature::PublicDiscovery)?;
    policy.require(Feature::Pairing)?;

    let _lock = file::lock()?;
    let executable = fs::canonicalize(env::current_exe()?)?;
    let workspace = super::definition()?;
    let expected = super::render(&executable)?;
    ensure!(
        workspace.read()?.as_deref() == Some(expected.as_str()),
        "Install the Kade workspace service from this executable first"
    );
    let fragment =
        file::output(systemctl().args(["show", "--property=FragmentPath", "--value", WORKSPACE]))?;
    check_fragment(&workspace, fragment.trim_end_matches('\n'))?;
    file::output(systemctl().args(["is-active", WORKSPACE]))
        .context("Start the installed Kade workspace service before enabling its publisher")?;
    let definition = unit_definition(UNIT, MARKER)?;
    let before = definition.read()?;
    check_unit(&definition)?;
    let (port, installed_args) = if let Some(contents) = &before {
        installed_command(contents)?
    } else {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        let port = NonZeroU16::new(socket.local_addr()?.port())
            .context("Cannot allocate a publisher UDP port")?;
        (port, "")
    };
    let replacement = match writes {
        WriteDirectories::Keep => None,
        WriteDirectories::Replace(paths) => Some(write_args(&paths)?),
    };
    let args = replacement.as_deref().unwrap_or(installed_args);
    let service = render(&executable, port, args)?;
    definition.write(before.as_deref(), &service)?;
    file::output(systemctl().arg("daemon-reload"))?;
    let restart = before.is_some_and(|old| old != service || replacement.is_some());
    let start = if restart {
        file::output(systemctl().args(["enable", UNIT]))?;
        file::output(systemctl().args(["restart", UNIT]))
    } else {
        file::output(systemctl().args(["enable", "--now", UNIT]))
    };
    start.context("Cannot start the Kade publisher service. Stop any manual publisher and check the user service log")?;
    Ok(())
}

fn installed_command(contents: &str) -> Result<(NonZeroU16, &str)> {
    let mut lines = contents
        .lines()
        .skip_while(|line| !line.starts_with("ExecStart=:"));
    let command = lines.next().context("Missing Kade publisher command")?;
    let (command, args) = if let Some(command) = command.strip_suffix(" \\") {
        let args = lines
            .next()
            .and_then(|line| line.strip_prefix("    "))
            .filter(|line| {
                ["--write-dir", "--write-tree", "--write-group-tree"]
                    .iter()
                    .any(|flag| line.starts_with(&format!("\"{flag}=/")))
                    && line.ends_with('"')
            })
            .context("Invalid Kade publisher write directory arguments")?;
        (command, args)
    } else {
        (command, "")
    };
    let port = command
        .rsplit_once(" peer publisher --service-port ")
        .and_then(|(_, port)| port.parse().ok())
        .context("The installed Kade publisher service has no valid UDP port")?;
    Ok((port, args))
}

fn write_args(paths: &[WriteLocation]) -> Result<String> {
    WriteGrants::open(paths.iter().map(|location| match location {
        WriteLocation::Directory(path) => WriteGrant::Directory(path.0.as_str().into()),
        WriteLocation::Tree(path) => WriteGrant::Tree(path.0.as_str().into()),
        WriteLocation::GroupTree(path) => WriteGrant::GroupTree(path.0.as_str().into()),
    }))
    .with_context(|| {
        let mut flags: Vec<_> = paths.iter().map(|location| location.argument().0).collect();
        flags.dedup();
        format!("Cannot use an upload directory from {}", flags.join(", "))
    })?;
    let args = paths
        .iter()
        .map(|location| {
            let (flag, path) = location.argument();
            quote(&format!("{flag}={path}"))
        })
        .collect::<Vec<_>>()
        .join(" ");
    Ok(args)
}

pub(super) fn remove() -> Result<()> {
    let definition = unit_definition(UNIT, MARKER)?;
    if definition
        .contents()?
        .is_none_or(|text| !definition.owns(&text))
    {
        return Ok(());
    }

    check_unit(&definition)?;
    file::output(systemctl().args(["disable", "--now", UNIT]))?;
    kade_paths::remove_state_file(&definition.path)?;
    file::output(systemctl().arg("daemon-reload"))?;
    Ok(())
}

fn check_unit(definition: &Definition) -> Result<()> {
    let properties = file::output(systemctl().args([
        "show",
        "--all",
        "--property=Id,FragmentPath,DropInPaths",
        UNIT,
    ]))?;
    let property = |key: &str| {
        properties
            .lines()
            .filter_map(|line| line.split_once('='))
            .find_map(|(name, value)| (name == key).then_some(value))
    };
    let fragment = property("FragmentPath").context("Missing systemd fragment path")?;
    check_fragment(definition, fragment)?;
    ensure!(
        property("Id") == Some(UNIT) && property("DropInPaths") == Some(""),
        "Refusing to change {UNIT} because systemd loads a different service or drop-ins"
    );
    Ok(())
}

fn render(executable: &Path, port: NonZeroU16, write_args: &str) -> Result<String> {
    let executable = quote(file::path_text(executable)?);
    let identity = absolute(kade_paths::identity()?)?;
    let identity = quote(&format!(
        "KADE_IDENTITY_FILE={}",
        file::path_text(&identity)?
    ));
    let environment = environment()?;
    let writes = if write_args.is_empty() {
        String::new()
    } else {
        format!(" \\\n    {write_args}")
    };
    Ok(format!(
        "{MARKER}\n\
        [Unit]\nDescription=Kade workspace publisher\n\
        BindsTo={WORKSPACE}\nAfter={WORKSPACE}\nPartOf={WORKSPACE}\n\n\
        [Service]\nType=notify\nExecStart=:{executable} peer publisher --service-port {port}{writes}\n\
        WorkingDirectory=%h\nEnvironment=XDG_RUNTIME_DIR=%t\nEnvironment={identity}\n{environment}\
        Restart=on-failure\nRestartSec=2s\nTimeoutStartSec=20s\n\n\
        [Install]\nWantedBy={WORKSPACE}\n"
    ))
}

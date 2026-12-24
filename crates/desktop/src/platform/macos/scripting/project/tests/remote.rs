use super::{Launch, Project, check_working_directory, cli, inspect, program, sessions, start};
use crate::platform::macos::scripting::request::FolderArgument;
use anyhow::{Context as _, Result, ensure};
use kade_client::api::session_id;
use kade_client::connection::{ClientPool, ConnectHost, hosts};
use kade_client::host::Host;
use kade_client::session::structure::LaunchDirectory;
use kade_config::{Config, Workspace};
use kade_protocol::BootId;
use kade_protocol::api::discovery::ProtocolPolicy;
use kade_protocol::api::request::{ApiRequest, SessionRequest};
use kade_protocol::api::session::SessionView;
use objc2_foundation::NSURL;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

fn new_project(folder: Option<&str>, command: Option<String>) -> Result<Project> {
    Ok(Project::New {
        name: Some("Same name".into()),
        folder: folder.map(str::to_owned),
        program: command.map(program).transpose()?,
    })
}

fn run(session: SessionView, folder: &str, marker: &Path) -> Result<Project> {
    Ok(Project::Run {
        session,
        directory: LaunchDirectory::Path(folder.to_owned()),
        program: program(format!("pwd > '{}'", marker.display()))?,
    })
}

fn fixture_root() -> Result<PathBuf> {
    let root = PathBuf::from(
        env::var_os("KADE_MAC_AUTOMATION_FIXTURE")
            .context("Set the private paired fixture root")?,
    );
    let desk = root.join("desk");
    ensure!(
        kade_paths::hosts()? == desk.join("kade/hosts")
            && kade_paths::identity()? == desk.join("device.key"),
        "Use the fixture device identity and saved host directory"
    );
    Ok(root)
}

#[test]
#[ignore = "requires the private paired fixture and KADE_MAC_AUTOMATION_CLI"]
fn apple_script_remote_project_launches_use_the_saved_machine() -> Result<()> {
    let root = fixture_root()?;
    let desk = root.join("desk");
    let build = root.join("build");
    let address = fs::read_to_string(root.join("address"))?;
    let pool = ClientPool::default();
    let connect = || pool.connect_host(ConnectHost::Address(address.trim().parse()?), None);
    let connected = connect()?;
    connected.name?;
    let remote = connected.host;
    check_remote_folder_arguments(&remote, &build)?;
    let snapshot = remote.catalog_feed(ProtocolPolicy::Exact)?.first;
    let epoch = snapshot.catalog.version.epoch;
    let observer = Host::directory(&build)?;
    let (_server, local, local_epoch) = start(&desk)?;
    assert_ne!(epoch, local_epoch);

    let local_only = Config::parse("return {workspace = {macos_script_launch = true}}")?.workspace;
    let remote_only =
        Config::parse("return {workspace = {macos_remote_script_launch = true}}")?.workspace;
    let local_project = Launch::try_new(
        &local,
        local_epoch,
        new_project(None, None)?,
        None,
        &local_only,
    )?
    .execute()?;
    let folder = build.join("Remote project");
    fs::create_dir(&folder)?;
    let path = folder.to_str().context("Fixture path must be UTF-8")?;
    let first = build.join("first.cwd");
    let path = FolderArgument::Text(path.into()).into_path(&remote)?;
    let create = || new_project(Some(&path), Some(format!("pwd > '{}'", first.display())));
    check_new_project_denials(
        &remote,
        epoch,
        local_epoch,
        create,
        &local_only,
        &remote_only,
    )?;
    assert!(!first.exists());
    assert_eq!(sessions(&observer, epoch)?, Vec::<SessionView>::new());

    let machine = Some(remote.identity());
    let launch = |project| Launch::try_new(&remote, epoch, project, machine, &remote_only);
    let project = launch(create()?)?.execute()?;
    let before = inspect(&observer, epoch, project.id)?;
    check_working_directory(&folder, &first)?;
    assert_eq!(before.windows.len(), 1);
    assert_eq!(before.active_window, before.windows.first().copied());
    assert_eq!(project.name, local_project.name);

    let second = build.join("second.cwd");
    for wrong in [local_project.clone(), deleted_session(&observer, epoch)?] {
        launch(run(wrong, &path, &second)?)?
            .execute()
            .expect_err("session absent from selected host");
    }
    assert!(!second.exists());
    assert_eq!(
        inspect(&observer, epoch, project.id)?.windows,
        before.windows
    );

    assert_eq!(
        launch(run(project.clone(), &path, &second)?)?.execute()?,
        project
    );
    check_working_directory(&folder, &second)?;
    let after = inspect(&observer, epoch, project.id)?;
    assert_eq!(after.windows.len(), 2);
    assert!(after.windows.contains(&before.windows[0]));
    assert_ne!(after.active_window, before.active_window);

    let saved = hosts::list()?.pop().context("Saved fixture host")?;
    let denied = build.join("denied.cwd");
    let command = || run(project.clone(), &path, &denied);
    let admitted = launch(command()?)?;
    hosts::forget(&saved.key)?;
    admitted.execute().expect_err("host no longer saved");
    connect()?.name?;

    revoke(&desk, &build, &remote, epoch)?;
    launch(command()?)?
        .execute()
        .expect_err("device grant revoked");
    assert!(!denied.exists());
    assert_eq!(
        inspect(&observer, epoch, project.id)?.windows,
        after.windows
    );
    assert_eq!(
        inspect(&local, local_epoch, local_project.id)?
            .windows
            .len(),
        1
    );
    assert_eq!(sessions(&local, local_epoch)?, [local_project]);
    pool.close();
    Ok(())
}

fn check_remote_folder_arguments(host: &Host, build: &Path) -> Result<()> {
    for path in [
        "/srv/Project folder",
        r"/srv/projects/name\with-backslash",
        "~/sample",
    ] {
        assert_eq!(FolderArgument::Text(path.into()).into_path(host)?, path);
    }
    let file = NSURL::from_file_path(build).context("Fixture folder URL")?;
    FolderArgument::File(file)
        .into_path(host)
        .expect_err("file URL for a remote directory");
    FolderArgument::Text("/tmp/a\0b".into())
        .into_path(host)
        .expect_err("NUL in the remote path");
    Ok(())
}

fn check_new_project_denials(
    host: &Host,
    epoch: BootId,
    stale_epoch: BootId,
    create: impl Fn() -> Result<Project>,
    local_only: &Workspace,
    remote_only: &Workspace,
) -> Result<()> {
    let machine = Some(host.identity());
    assert!(Launch::try_new(host, epoch, create()?, machine, local_only).is_err());
    assert!(Launch::try_new(host, epoch, create()?, None, remote_only).is_err());
    assert!(Launch::try_new(host, epoch, create()?, Some("local"), remote_only).is_err());
    Launch::try_new(host, stale_epoch, create()?, machine, remote_only)?
        .execute()
        .expect_err("server run changed");
    for invalid in [
        "~/Remote project",
        "Remote project",
        "/nonexistent/kade-project",
    ] {
        let project = new_project(Some(invalid), Some("pwd".into()))?;
        assert!(
            Launch::try_new(host, epoch, project, machine, remote_only)?
                .execute()
                .is_err(),
            "{invalid}"
        );
    }
    Ok(())
}

fn deleted_session(host: &Host, epoch: BootId) -> Result<SessionView> {
    let session = SessionView {
        id: session_id(),
        name: "Deleted session".into(),
    };
    for request in [
        SessionRequest::Create {
            id: session.id,
            name: Some(session.name.clone()),
            initial_windows: Vec::new(),
        },
        SessionRequest::Delete { id: session.id },
    ] {
        host.workspace_request_in_epoch(&ApiRequest::Session(request), Some(epoch))?
            .read_all()?;
    }
    Ok(session)
}

fn revoke(desk: &Path, build: &Path, host: &Host, epoch: BootId) -> Result<()> {
    let output = cli(desk)?.args(["peer", "id"]).output()?;
    ensure!(output.status.success(), "Read fixture device ID");
    let device = String::from_utf8(output.stdout)?;
    let status = cli(build)?
        .args(["peer", "revoke", device.trim()])
        .status()?;
    ensure!(status.success(), "Revoke the fixture device");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if sessions(host, epoch).is_err() && host.access_denied() {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "Host did not revoke fixture access"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

use super::{Launch, Project, program};
use crate::platform::macos::scripting::request::FolderArgument;
use anyhow::{Context as _, Result, ensure};
use kade_client::api;
use kade_client::host::Host;
use kade_client::session::structure::LaunchDirectory;
use kade_config::Config;
use kade_protocol::api::request::{ApiRequest, SessionRequest};
use kade_protocol::api::session::{SessionInfo, SessionView};
use kade_protocol::{BootId, SessionId};
use objc2_foundation::NSURL;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, slice, thread};

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

fn cli(root: &Path) -> Result<Command> {
    let cli = env::var_os("KADE_MAC_AUTOMATION_CLI")
        .context("Set KADE_MAC_AUTOMATION_CLI to the test CLI")?;
    let mut command = Command::new(cli);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root)
        .env("XDG_DATA_HOME", root)
        .env("XDG_STATE_HOME", root)
        .env("SHELL", "/bin/sh")
        .env("KADE_RESUME", "0")
        .env("KADE_SOCKET", root.join("tty.sock"))
        .env("KADE_IDENTITY_FILE", root.join("device.key"))
        .current_dir(root)
        .stdin(Stdio::null());
    Ok(command)
}

fn start(root: &Path) -> Result<(Server, Host, BootId)> {
    let socket = root.join("tty.sock");
    let mut server = Server(cli(root)?.args(["host", "--bare"]).spawn()?);
    let deadline = Instant::now() + Duration::from_secs(5);
    let stream = loop {
        if let Ok(stream) = UnixStream::connect(&socket) {
            break stream;
        }
        ensure!(server.0.try_wait()?.is_none(), "The test server exited");
        ensure!(Instant::now() < deadline, "The test server did not start");
        thread::sleep(Duration::from_millis(10));
    };
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let epoch = api::probe(&mut &stream, &mut &stream)?.epoch;
    Ok((server, Host::socket(socket)?, epoch))
}

fn sessions(host: &Host, epoch: BootId) -> Result<Vec<SessionView>> {
    let list = ApiRequest::Session(SessionRequest::List {
        include_closed: false,
    });
    let mut reply = host.workspace_request_in_epoch(&list, Some(epoch))?;
    let mut sessions = Vec::new();
    while let Some(session) = reply.row(b'm')? {
        sessions.push(session);
    }
    Ok(sessions)
}

fn inspect(host: &Host, epoch: BootId, id: SessionId) -> Result<SessionInfo> {
    let command = ApiRequest::Session(SessionRequest::Inspect { id });
    Ok(host
        .workspace_request_in_epoch(&command, Some(epoch))?
        .one(b'm')?)
}

fn check_working_directory(folder: &Path, marker: &Path) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let expected = folder.to_str().context("Test folder must be UTF-8")?;
    loop {
        if let Ok(recorded) = fs::read_to_string(marker)
            && recorded.trim_end() == expected
        {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "Shell did not write its working directory to {}",
            marker.display()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "requires a matching CLI via KADE_MAC_AUTOMATION_CLI"]
fn apple_script_project_launches_commit_in_the_selected_session() -> Result<()> {
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(Path::new("/tmp").canonicalize()?)?;
    let (_server, host, epoch) = start(temp.path())?;
    let folder = temp.path().join("Disposable project");
    fs::create_dir(&folder)?;
    let first = temp.path().join("first.cwd");
    let second = temp.path().join("second.cwd");
    let first_command = format!("pwd > '{}'", first.display());
    let enabled = Config::parse("return {workspace = {macos_script_launch = true}}")?.workspace;
    let remote_only =
        Config::parse("return {workspace = {macos_remote_script_launch = true}}")?.workspace;

    let new_project = |name: &str, folder: &Path, text: &str| -> Result<Project> {
        let url = NSURL::from_file_path(folder).context("Fixture folder URL")?;
        Ok(Project::New {
            name: Some(name.into()),
            folder: Some(FolderArgument::File(url).into_path(&host)?),
            program: Some(program(text.into())?),
        })
    };
    let create = new_project("Project", &folder, &first_command)?;
    assert!(Launch::try_new(&host, epoch, create, None, &remote_only).is_err());
    assert!(!first.exists());

    let missing = new_project("Missing folder", &folder.join("missing"), "true")?;
    Launch::try_new(&host, epoch, missing, None, &enabled)?
        .execute()
        .expect_err("missing local folder");
    assert_eq!(sessions(&host, epoch)?, Vec::<SessionView>::new());

    let create = new_project("Project", &folder, &first_command)?;
    let project = Launch::try_new(&host, epoch, create, None, &enabled)?.execute()?;
    assert_eq!(sessions(&host, epoch)?, slice::from_ref(&project));
    let before = inspect(&host, epoch, project.id)?;
    assert_eq!(before.windows.len(), 1);
    assert_eq!(before.active_window, before.windows.first().copied());
    check_working_directory(&folder, &first)?;

    let other = new_project("Other", &folder, "true")?;
    let other = Launch::try_new(&host, epoch, other, None, &enabled)?.execute()?;
    let run = Project::Run {
        session: project.clone(),
        directory: LaunchDirectory::Path(
            FolderArgument::Text(folder.to_str().context("Test folder must be UTF-8")?.into())
                .into_path(&host)?,
        ),
        program: program(format!("pwd > '{}'", second.display()))?,
    };
    assert_eq!(
        Launch::try_new(&host, epoch, run, None, &enabled)?.execute()?,
        project
    );
    check_working_directory(&folder, &second)?;
    let after = inspect(&host, epoch, project.id)?;
    assert_eq!(after.windows.len(), 2);
    assert!(after.windows.contains(&before.windows[0]));
    assert_ne!(after.active_window, before.active_window);
    assert_eq!(inspect(&host, epoch, other.id)?.windows.len(), 1);
    Ok(())
}
mod remote;

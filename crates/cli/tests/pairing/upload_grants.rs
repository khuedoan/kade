use super::{cli, output, private_runtime, with_input};
use anyhow::{Context as _, Result, ensure};
use kade_transport::iroh::address;
use rustix::process::getegid;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, chown};
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::process::{Child, Command};
use tokio::time;

fn local(home: &Path, identity: &str, command: &str, args: &[&str]) -> Command {
    let mut command = cli(home, identity, command, args);
    command
        .env("XDG_RUNTIME_DIR", home)
        .env("SHELL", "/bin/sh")
        .env_remove("KADE_SOCKET")
        .env_remove("KADE_RESUME")
        .env_remove("KADE_BLOCK");
    command
}

fn uploads(home: &Path, args: &[&str]) -> Command {
    let mut command = local(home, "owner", "peer", &["uploads"]);
    command.args(args);
    command
}

async fn wait_for(child: &mut Child, mut check: Command) -> Result<()> {
    time::timeout(Duration::from_secs(8), async {
        loop {
            ensure!(child.try_wait()?.is_none(), "The local process stopped");
            if check.output().await?.status.success() {
                return Ok(());
            }
            time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .context("The local process did not become ready")?
}

async fn copy(client: &Path, identity: &str, path: &Path, host: &str) -> Result<Output> {
    let destination = format!(":{}", path.display());
    with_input(
        local(client, identity, "cp", &["report", &destination]),
        host,
    )
    .await
}

fn refused(result: &Output, reason: &str) {
    assert!(!result.status.success(), "The command succeeded");
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(message.contains(reason), "{message}");
}

enum Pairing {
    Invitation,
    SshBootstrap,
}

impl Pairing {
    async fn connect(self, owner: &Path, client: &Path) -> Result<String> {
        match self {
            Self::Invitation => {
                let invitation =
                    output(local(owner, "owner", "peer", &["invite"]).output().await?)?;
                output(
                    with_input(
                        local(
                            client,
                            "client",
                            "peer",
                            &["api", "request", r#"{"op":"server.info"}"#],
                        ),
                        &invitation,
                    )
                    .await?,
                )?;
                Ok(address::ticket(&address::parse_ticket(&invitation)?)?)
            }
            Self::SshBootstrap => {
                let id = output(local(client, "client", "peer", &["id"]).output().await?)?;
                output(
                    local(owner, "owner", "peer", &["bootstrap", &id])
                        .output()
                        .await?,
                )
            }
        }
    }
}

struct Connected<'a> {
    owner: &'a Path,
    client: &'a Path,
    route: &'a str,
}

impl Connected<'_> {
    async fn uploads(&self, args: &[&str]) -> Result<String> {
        output(uploads(self.owner, args).output().await?)
    }

    async fn copy(&self, path: &Path) -> Result<Output> {
        copy(self.client, "client", path, self.route).await
    }

    async fn directory_grant(&self) -> Result<()> {
        let incoming = self.owner.join("incoming files");
        fs::create_dir(&incoming)?;
        let dir = incoming.to_str().unwrap();
        let destination = incoming.join("report");
        let first = self.copy(&destination).await?;
        refused(&first, "kade peer uploads allow dir DIR");
        refused(&first, "--remember");
        assert!(!destination.exists());
        assert_eq!(self.uploads(&["list"]).await?, "");
        refused(
            &uploads(self.client, &["allow", "dir", dir])
                .output()
                .await?,
            "No running",
        );

        for _ in 0..2 {
            self.uploads(&["allow", "dir", dir]).await?;
        }
        assert_eq!(self.uploads(&["list"]).await?, format!("dir\t{dir}"));
        output(self.copy(&destination).await?)?;
        assert_eq!(fs::read(&destination)?, b"first version\n");
        self.directory_boundaries(&incoming).await?;

        refused(
            &uploads(self.owner, &["allow", "tree", dir])
                .output()
                .await?,
            "Withdraw the existing grant",
        );
        for _ in 0..2 {
            self.uploads(&["withdraw", dir]).await?;
        }
        assert_eq!(self.uploads(&["list"]).await?, "");
        let after_withdrawal = incoming.join("after-withdrawal");
        refused(&self.copy(&after_withdrawal).await?, "grant");
        assert!(!after_withdrawal.exists());
        assert_eq!(fs::read(&destination)?, b"first version\n");
        Ok(())
    }

    async fn directory_boundaries(&self, incoming: &Path) -> Result<()> {
        let nested = incoming.join("project/build");
        let outside = self.owner.join("outside");
        fs::create_dir_all(&nested)?;
        fs::create_dir(&outside)?;

        let nested_destination = nested.join("report");
        let outside_destination = outside.join("report");
        let unpaired_destination = incoming.join("unpaired");
        refused(
            &self.copy(&nested_destination).await?,
            "kade peer uploads allow tree DIR",
        );
        refused(&self.copy(&outside_destination).await?, "grant");
        refused(
            &copy(self.client, "unpaired", &unpaired_destination, self.route).await?,
            "device not allowed",
        );
        assert!(!nested_destination.exists());
        assert!(!outside_destination.exists());
        assert!(!unpaired_destination.exists());
        Ok(())
    }

    async fn tree_grants(&self) -> Result<()> {
        let project = self.owner.join("checkout");
        let nested = project.join("project/build");
        let group = self.owner.join("group work");
        fs::create_dir_all(&nested)?;
        fs::create_dir(&group)?;
        chown(&group, None, Some(getegid().as_raw()))?;
        fs::set_permissions(&group, fs::Permissions::from_mode(0o770))?;

        self.uploads(&["allow", "tree", project.to_str().unwrap()])
            .await?;
        let nested_destination = nested.join("report");
        output(self.copy(&nested_destination).await?)?;
        assert_eq!(fs::read(&nested_destination)?, b"first version\n");

        let group_dir = group.to_str().unwrap();
        let group_destination = group.join("report");
        refused(
            &uploads(self.owner, &["allow", "tree", group_dir])
                .output()
                .await?,
            "group writes",
        );
        refused(&self.copy(&group_destination).await?, "grant");
        assert!(!group_destination.exists());
        self.uploads(&["allow", "group-tree", group_dir]).await?;
        output(self.copy(&group_destination).await?)?;
        assert_eq!(fs::read(&group_destination)?, b"first version\n");

        let child = project.join("group subdirectory");
        fs::create_dir(&child)?;
        chown(&child, None, Some(getegid().as_raw()))?;
        fs::set_permissions(&child, fs::Permissions::from_mode(0o770))?;
        refused(
            &self.copy(&child.join("report")).await?,
            "kade peer uploads allow group-tree DIR",
        );
        Ok(())
    }
}

async fn named_uploads(pairing: Pairing) -> Result<()> {
    let owner_home = private_runtime()?;
    let client_home = private_runtime()?;
    let owner = fs::canonicalize(owner_home.path())?;
    let client = fs::canonicalize(client_home.path())?;
    fs::write(client.join("report"), b"first version\n")?;

    let mut workspace = start_workspace(&owner).await?;
    let mut publisher = start_background(&owner).await?;

    let route = pairing.connect(&owner, &client).await?;
    let connected = Connected {
        owner: &owner,
        client: &client,
        route: &route,
    };
    connected.directory_grant().await?;
    connected.tree_grants().await?;
    publisher.kill().await?;
    workspace.kill().await?;
    Ok(())
}

#[tokio::test]
async fn named_upload_grants_after_an_invitation() -> Result<()> {
    time::timeout(Duration::from_secs(45), named_uploads(Pairing::Invitation)).await?
}

#[tokio::test]
async fn named_upload_grants_after_desktop_ssh_bootstrap() -> Result<()> {
    time::timeout(
        Duration::from_secs(45),
        named_uploads(Pairing::SshBootstrap),
    )
    .await?
}

async fn start_background(owner: &Path) -> Result<Child> {
    let mut publisher = local(owner, "owner", "peer", &["publisher", "--direct-only"])
        .stdin(Stdio::null())
        .spawn()?;
    wait_for(&mut publisher, uploads(owner, &["list"])).await?;
    Ok(publisher)
}

async fn start_workspace(owner: &Path) -> Result<Child> {
    let mut workspace = local(owner, "owner", "host", &[])
        .stdin(Stdio::null())
        .spawn()?;
    wait_for(&mut workspace, local(owner, "owner", "server", &["check"])).await?;
    Ok(workspace)
}

async fn command(owner: &Path, args: &[&str]) -> Result<String> {
    output(uploads(owner, args).output().await?)
}

async fn failed_grant_edits(
    owner: &Path,
    client: &Path,
    route: &str,
    saved: &Path,
    failed: &Path,
) -> Result<()> {
    let identity = output(local(owner, "owner", "peer", &["id"]).output().await?)?;
    let state = owner.join(format!("invitation-uploads-{identity}.json"));
    fs::set_permissions(&state, fs::Permissions::from_mode(0o644))?;
    refused(
        &uploads(
            owner,
            &["allow", "dir", failed.to_str().unwrap(), "--remember"],
        )
        .output()
        .await?,
        "private file",
    );
    refused(
        &uploads(owner, &["withdraw", saved.to_str().unwrap()])
            .output()
            .await?,
        "private file",
    );
    refused(
        &copy(client, "client", &failed.join("report"), route).await?,
        "no upload grant",
    );
    output(copy(client, "client", &saved.join("after-failure"), route).await?)?;
    fs::set_permissions(&state, fs::Permissions::from_mode(0o600))?;
    refused(
        &uploads(owner, &["allow", "dir", "relative", "--remember"])
            .output()
            .await?,
        "path",
    );
    Ok(())
}

async fn withdraw_with_manual_publisher(
    owner: &Path,
    client: &Path,
    saved: &Path,
    manual_dir: &Path,
) -> Result<()> {
    let mut manual = local(
        owner,
        "owner",
        "peer",
        &[
            "serve",
            "--direct-only",
            "--paired",
            "--write-dir",
            manual_dir.to_str().unwrap(),
        ],
    )
    .spawn()?;
    let route = BufReader::new(manual.stdout.take().context("Missing publisher output")?)
        .lines()
        .next_line()
        .await?
        .context("The manual publisher stopped before it printed its address")?;
    refused(
        &copy(client, "client", &saved.join("on-manual"), &route).await?,
        "kade peer serve --write-dir DIR",
    );
    for _ in 0..2 {
        command(owner, &["withdraw", saved.to_str().unwrap()]).await?;
    }
    assert_eq!(command(owner, &["list", "--remembered"]).await?, "");
    output(copy(client, "client", &manual_dir.join("on-manual"), &route).await?)?;
    manual.kill().await?;
    Ok(())
}

async fn remember_one_grant(
    owner: &Path,
    client: &Path,
    saved: &Path,
    temporary: &Path,
    failed: &Path,
) -> Result<()> {
    let dir = saved.to_str().unwrap();
    let temporary_dir = temporary.to_str().unwrap();
    let remember = ["allow", "dir", dir, "--remember"];
    let mut publisher = start_background(owner).await?;
    let route = Pairing::SshBootstrap.connect(owner, client).await?;
    command(owner, &["allow", "dir", dir]).await?;
    command(owner, &["allow", "dir", temporary_dir]).await?;
    assert_eq!(command(owner, &["list", "--remembered"]).await?, "");
    for _ in 0..2 {
        command(owner, &remember).await?;
    }
    command(owner, &["allow", "dir", dir]).await?;
    assert_eq!(
        command(owner, &["list", "--remembered"]).await?,
        format!("dir\t{dir}")
    );
    output(copy(client, "client", &saved.join("report"), &route).await?)?;
    output(copy(client, "client", &temporary.join("report"), &route).await?)?;

    failed_grant_edits(owner, client, &route, saved, failed).await?;
    publisher.kill().await?;
    Ok(())
}

async fn assert_saved_identity_scope(owner: &Path, saved: &Path) -> Result<()> {
    assert_eq!(
        command(owner, &["list", "--remembered"]).await?,
        format!("dir\t{}", saved.display())
    );
    assert_eq!(
        output(
            uploads(owner, &["list", "--remembered"])
                .env("KADE_IDENTITY_FILE", owner.join("other-device"))
                .output()
                .await?
        )?,
        ""
    );
    assert!(!owner.join("other-device").exists());
    Ok(())
}

async fn check_restarted_grants(
    owner: &Path,
    client: &Path,
    saved: &Path,
    temporary: &Path,
    failed: &Path,
) -> Result<()> {
    let dir = saved.to_str().unwrap();
    let failed_dir = failed.to_str().unwrap();
    let mut publisher = start_background(owner).await?;
    let route = Pairing::SshBootstrap.connect(owner, client).await?;
    assert_eq!(command(owner, &["list"]).await?, format!("dir\t{dir}"));
    output(copy(client, "client", &saved.join("after-restart"), &route).await?)?;
    for path in [temporary, failed] {
        refused(
            &copy(client, "client", &path.join("after-restart"), &route).await?,
            "no upload grant",
        );
    }
    command(owner, &["allow", "dir", failed_dir, "--remember"]).await?;
    for _ in 0..2 {
        command(owner, &["withdraw", failed_dir]).await?;
    }
    assert_eq!(
        command(owner, &["list", "--remembered"]).await?,
        format!("dir\t{dir}")
    );
    refused(
        &copy(
            client,
            "client",
            &failed.join("after-live-withdraw"),
            &route,
        )
        .await?,
        "no upload grant",
    );
    publisher.kill().await?;
    Ok(())
}

async fn check_withdrawn_grants(
    owner: &Path,
    client: &Path,
    saved: &Path,
    temporary: &Path,
) -> Result<()> {
    let mut publisher = start_background(owner).await?;
    let route = Pairing::SshBootstrap.connect(owner, client).await?;
    assert_eq!(command(owner, &["list"]).await?, "");
    for path in [saved, temporary] {
        refused(
            &copy(client, "client", &path.join("after-withdraw"), &route).await?,
            "no upload grant",
        );
    }
    assert_eq!(fs::read(saved.join("after-restart"))?, b"first version\n");
    publisher.kill().await?;
    Ok(())
}

async fn remembered_uploads(owner: &Path, client: &Path) -> Result<()> {
    let saved = owner.join("remembered");
    let temporary = owner.join("temporary");
    let failed = owner.join("failed");
    for path in [&saved, &temporary, &failed] {
        fs::create_dir(path)?;
    }
    assert_eq!(command(owner, &["list", "--remembered"]).await?, "");
    refused(
        &uploads(
            owner,
            &["allow", "dir", saved.to_str().unwrap(), "--remember"],
        )
        .output()
        .await?,
        "No running",
    );

    remember_one_grant(owner, client, &saved, &temporary, &failed).await?;
    assert_saved_identity_scope(owner, &saved).await?;
    check_restarted_grants(owner, client, &saved, &temporary, &failed).await?;
    #[cfg(target_os = "linux")]
    managed_uploads(owner, client, &saved, &temporary).await?;
    withdraw_with_manual_publisher(owner, client, &saved, &temporary).await?;
    check_withdrawn_grants(owner, client, &saved, &temporary).await
}

#[cfg(target_os = "linux")]
async fn managed_uploads(owner: &Path, client: &Path, saved: &Path, managed: &Path) -> Result<()> {
    use std::net::{Ipv4Addr, UdpSocket};
    use tokio::net::UnixDatagram;

    let port = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?
        .local_addr()?
        .port()
        .to_string();
    let notify_path = owner.join("notify.sock");
    let notify = UnixDatagram::bind(&notify_path)?;
    let mut publisher = local(
        owner,
        "owner",
        "peer",
        &[
            "publisher",
            "--service-port",
            &port,
            "--write-dir",
            managed.to_str().unwrap(),
        ],
    )
    .env("NOTIFY_SOCKET", notify_path)
    .spawn()?;
    let mut ready = [0; 32];
    let count = time::timeout(Duration::from_secs(10), notify.recv(&mut ready)).await??;
    assert_eq!(&ready[..count], b"READY=1");
    let route = Pairing::SshBootstrap.connect(owner, client).await?;
    refused(
        &copy(client, "client", &saved.join("on-managed"), &route).await?,
        "kade server install ssh://USER@HOST --label LABEL --write-dir DIR",
    );
    refused(
        &uploads(
            owner,
            &["allow", "dir", saved.to_str().unwrap(), "--remember"],
        )
        .output()
        .await?,
        "No running",
    );
    assert_eq!(
        command(owner, &["list", "--remembered"]).await?,
        format!("dir\t{}", saved.display())
    );
    output(copy(client, "client", &managed.join("on-managed"), &route).await?)?;
    publisher.kill().await?;
    Ok(())
}

#[tokio::test]
async fn remembered_upload_grants_reload_and_can_be_withdrawn_while_stopped() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let owner_home = private_runtime()?;
        let client_home = private_runtime()?;
        let owner = fs::canonicalize(owner_home.path())?;
        let client = fs::canonicalize(client_home.path())?;
        fs::write(client.join("report"), b"first version\n")?;
        let mut workspace = start_workspace(&owner).await?;
        remembered_uploads(&owner, &client).await?;
        workspace.kill().await?;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn restart_keeps_a_narrower_remembered_upload_grant() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let owner_home = private_runtime()?;
        let client_home = private_runtime()?;
        let owner = fs::canonicalize(owner_home.path())?;
        let client = fs::canonicalize(client_home.path())?;
        let tree = owner.join("tree");
        let inner = tree.join("inner");
        fs::create_dir_all(&inner)?;
        chown(&inner, None, Some(getegid().as_raw()))?;
        fs::write(client.join("report"), b"first version\n")?;

        let mut workspace = start_workspace(&owner).await?;
        let mut publisher = start_background(&owner).await?;
        let inner_dir = inner.to_str().unwrap();
        let parent = ["allow", "group-tree", tree.to_str().unwrap(), "--remember"];
        command(&owner, &["allow", "tree", inner_dir]).await?;
        refused(&uploads(&owner, &parent).output().await?, "inner grant");
        command(&owner, &["allow", "tree", inner_dir, "--remember"]).await?;
        command(&owner, &parent).await?;
        publisher.kill().await?;

        fs::set_permissions(&inner, fs::Permissions::from_mode(0o770))?;
        let mut publisher = start_background(&owner).await?;
        let route = Pairing::SshBootstrap.connect(&owner, &client).await?;
        let target = inner.join("report");
        refused(
            &copy(&client, "client", &target, &route).await?,
            "The granted upload folder is unavailable",
        );
        assert!(!target.exists());
        output(copy(&client, "client", &tree.join("report"), &route).await?)?;
        fs::set_permissions(&inner, fs::Permissions::from_mode(0o700))?;
        output(copy(&client, "client", &target, &route).await?)?;
        assert_eq!(fs::read(&target)?, b"first version\n");
        publisher.kill().await?;
        workspace.kill().await?;
        Ok(())
    })
    .await?
}

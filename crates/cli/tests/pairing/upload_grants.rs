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

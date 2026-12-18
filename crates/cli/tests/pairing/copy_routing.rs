use super::{Publisher, cli, output, private_runtime, run, with_input, workspace};
use anyhow::{Context as _, Result};
use kade_transport::iroh::address;
use std::fs;
use std::path::Path;
use std::process::Output;
use std::time::Duration;
use tokio::time;

fn check_download(directory: &Path) -> Result<()> {
    for (name, expected) in [("[first]", b"first".as_slice()), ("second", b"second")] {
        let path = directory.join(name);
        assert_eq!(
            fs::read(&path).with_context(|| format!("Read {path:?}"))?,
            expected
        );
    }
    Ok(())
}

fn check_relay(publisher: &Path, output: &str) -> Result<()> {
    let mut paths = output.lines().map(Path::new);
    for bytes in [b"first".as_slice(), b"second"] {
        let path = paths.next().context("Missing relayed file")?;
        assert!(path.starts_with(publisher));
        assert_eq!(fs::read(path)?, bytes);
    }
    assert!(paths.next().is_none());
    Ok(())
}

fn check_rejection(result: Output, error: &str) -> Result<()> {
    assert!(!result.status.success());
    assert_eq!(result.stdout, [] as [u8; 0]);
    let stderr = String::from_utf8(result.stderr)?;
    assert!(stderr.contains(error), "{stderr}");
    Ok(())
}

#[tokio::test]
async fn conflicting_copy_options_fail_before_reading_a_ticket() -> Result<()> {
    let home = private_runtime()?;
    for (args, reason) in [
        (["-r", "--replace", "project", ":"], "-r --refresh"),
        (["-r", "--replace", ":project", "received"], "-r --refresh"),
        (
            ["--literal", "--wildcard", ":[id].tsx", "conflict"],
            "--wildcard",
        ),
    ] {
        let mut child = cli(home.path(), "client", "cp", &args).spawn()?;
        let _ticket = child.stdin.take().context("Missing ticket pipe")?;
        let result = time::timeout(Duration::from_secs(10), child.wait_with_output()).await??;
        check_rejection(result, reason)?;
    }
    Ok(())
}

#[tokio::test]
async fn copy_groups_sources_by_publisher_identity() -> Result<()> {
    time::timeout(Duration::from_secs(45), async {
        let desk_home = private_runtime()?;
        let (build_home, _build_socket) = workspace()?;
        let (other_home, _other_socket) = workspace()?;
        let desk = fs::canonicalize(desk_home.path())?;
        let build = fs::canonicalize(build_home.path())?;
        let other = fs::canonicalize(other_home.path())?;

        let device = output(run(&desk, "client", &["id"], "").await?)?;
        let publisher = Publisher::serve(build_home.path(), &["--allow", &device]).await?;
        let second = Publisher::serve(other_home.path(), &["--allow", &device]).await?;
        let copy = |args: &[&str]| {
            let mut command = cli(&desk, "client", args[0], &args[1..]);
            command
                .env("XDG_RUNTIME_DIR", &desk)
                .env("KADE_SOCKET", desk.join("tty.sock"));
            command
        };
        for (label, ticket) in [("Build", &publisher.ticket), ("Other", &second.ticket)] {
            output(
                copy(&["hosts", "add", label, ticket, "--local"])
                    .output()
                    .await?,
            )?;
        }
        fs::write(build.join("[first]"), b"first")?;
        fs::write(build.join("f"), b"wrong")?;
        fs::write(build.join("second"), b"second")?;
        fs::write(other.join("second"), b"other")?;
        let key = address::public_id(&publisher.ticket)?;
        let selected = format!(":{}/[first]", build.display());
        let named = format!("Build:{}/second", build.display());
        let keyed = format!("{key}:{}/[first]", build.display());
        let mismatched = format!("Other:{}/second", other.display());

        for directory in ["selected", "alias", "explicit", "stdin", "lua", "rejected"] {
            fs::create_dir(desk.join(directory))?;
        }
        let successful = [
            (
                vec!["-S", "bUiLd", "cp", &selected, &named, "selected/"],
                "selected",
            ),
            (vec!["cp", &keyed, &named, "alias/"], "alias"),
            (
                vec!["-S", "missing", "cp", &keyed, &named, "explicit/"],
                "explicit",
            ),
        ];
        for (args, directory) in successful {
            let result = copy(&args).env("KADE_SERVER", "missing").output().await?;
            assert_eq!(
                output(result)
                    .with_context(|| format!("kade {args:?}"))?
                    .lines()
                    .count(),
                2
            );
            check_download(&desk.join(directory))?;
        }

        output(
            with_input(
                copy(&["cp", &selected, &named, "stdin/"]),
                &publisher.ticket,
            )
            .await?,
        )?;
        check_download(&desk.join("stdin"))?;

        let script = format!("assert(#kade.cp({{{selected:?}, {named:?}}}, 'lua/') == 2)");
        output(
            copy(&["-S", "Build", "lua", "-e", &script])
                .output()
                .await?,
        )?;
        check_download(&desk.join("lua"))?;
        let script = format!("kade.cp({keyed:?}, 'lua/wildcard', {{wildcard = true}})");
        let args = ["-S", "Build", "lua", "-e", &script];
        output(copy(&args).output().await?)?;
        assert_eq!(fs::read(desk.join("lua/wildcard"))?, b"wrong");

        let result = copy(&["-S", "Build", "cp", &selected, &named, "Other:"])
            .output()
            .await?;
        check_relay(&other, &output(result)?)?;

        let unknown = format!("Missing:{}/second", build.display());
        for (source, error) in [
            (mismatched.as_str(), "Choose sources on one machine"),
            ("local", "Choose sources on one machine"),
            (unknown.as_str(), "Unknown host"),
        ] {
            let result = copy(&["-S", "Build", "cp", &selected, source, "rejected/"])
                .output()
                .await?;
            check_rejection(result, error)?;
            assert_eq!(fs::read_dir(desk.join("rejected"))?.count(), 0);
        }

        let result = copy(&["-S", "Build", "cp", &selected, ":"])
            .output()
            .await?;
        check_rejection(result, "Name at least one host")?;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn copy_checks_preflight_admission_before_selecting_a_wildcard() -> Result<()> {
    use iroh::endpoint::{ReadToEndError, presets};
    use iroh::{Endpoint, RelayMode};
    use kade_protocol::filesystem::DOWNLOAD_CHECK_SERVICE;
    use kade_transport::iroh::service::Protocol;
    use std::net::Ipv4Addr;

    time::timeout(Duration::from_secs(25), async {
        let desk = private_runtime()?;
        let publisher = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::LOCALHOST, 0))?
            .alpns(vec![Protocol::Workspace.alpn().to_vec()])
            .bind()
            .await?;
        let ticket = address::ticket(&publisher.addr())?;
        let mut command = cli(
            desk.path(),
            "client",
            "-S",
            &[&ticket, "cp", ":missing-*", "."],
        );

        let refuse_preflight = async {
            let connection = publisher
                .accept()
                .await
                .context("Expected a copy client")?
                .await?;
            let (mut send, mut recv) = connection.accept_bi().await?;
            let mut service = [0];
            recv.read_exact(&mut service).await?;
            assert_eq!(service, [DOWNLOAD_CHECK_SERVICE]);
            send.write_all(&[1]).await?;
            send.finish()?;

            match recv.read_to_end(0).await {
                Ok(bytes) => assert_eq!(bytes, [] as [u8; 0]),
                Err(ReadToEndError::Read(_)) => (),
                Err(error) => return Err(error.into()),
            }
            assert!(
                connection.accept_bi().await.is_err(),
                "Unexpected selection stream"
            );
            Ok::<_, anyhow::Error>(())
        };
        let (result, ()) =
            tokio::try_join!(async { Ok(command.output().await?) }, refuse_preflight)?;
        let advice = format!("Update Kade on host {}", publisher.id());
        check_rejection(result, &advice)?;
        publisher.close().await;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn copy_uses_file_services_without_a_live_workspace() -> Result<()> {
    time::timeout(Duration::from_secs(25), async {
        let desk = private_runtime()?;
        let (home, socket) = workspace()?;
        let root = fs::canonicalize(home.path())?;
        let inbox = root.join("inbox");
        kade_paths::private_directory(&inbox)?;
        let device = output(run(desk.path(), "client", &["id"], "").await?)?;
        let publisher = Publisher::serve(
            &root,
            &["--allow", &device, "--write-dir", inbox.to_str().unwrap()],
        )
        .await?;
        drop(socket);

        let command = |name, args: &[&str]| {
            let mut command = cli(desk.path(), "client", name, args);
            command
                .env("KADE_SOCKET", desk.path().join("tty.sock"))
                .env("XDG_RUNTIME_DIR", desk.path());
            command
        };
        output(
            command("hosts", &["add", "Files", &publisher.ticket, "--local"])
                .output()
                .await?,
        )?;
        fs::write(desk.path().join("file.txt"), b"contents")?;
        let destination = format!("Files:{}/", inbox.display());
        output(command("cp", &["file.txt", &destination]).output().await?)?;
        assert_eq!(fs::read(inbox.join("file.txt"))?, b"contents");

        let pattern = format!(":{}/*.txt", inbox.display());
        fs::create_dir(desk.path().join("out"))?;
        output(with_input(command("cp", &[&pattern, "out/"]), &publisher.ticket).await?)?;
        assert_eq!(fs::read(desk.path().join("out/file.txt"))?, b"contents");
        Ok(())
    })
    .await?
}

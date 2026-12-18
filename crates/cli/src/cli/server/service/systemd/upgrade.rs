use super::super::Startup;
use super::super::file::{self, Definition};
use super::super::report::Output;
use super::super::signed::SignedInstall;
use super::{UNIT, Workspace, check_fragment, definition, install, render, systemctl};
use anyhow::{Context as _, Result, ensure};
use kade_release::{Digest, Feed};
use rustix::process::getuid;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{env, thread};

#[derive(Clone, Copy)]
pub(in crate::cli::server::service) enum ManagedUpload {
    Replace(Digest),
    Signed(SignedInstall),
}

#[derive(Clone, Copy)]
enum DirectoryAccess {
    OwnerWritable,
    Private,
}

struct Receipt {
    path: PathBuf,
    evidence: Vec<u8>,
}

pub(in crate::cli::server::service) fn apply_upload(
    startup: Startup,
    upload: ManagedUpload,
) -> Result<()> {
    let home = fs::canonicalize(env::var_os("HOME").context("Missing SSH home directory")?)?;
    check_directory(&home, DirectoryAccess::OwnerWritable)?;

    let directory = home.join(".kade-ssh");
    let staged = env::current_exe()?;
    let stage = staged.parent().context("Missing SSH staging directory")?;
    ensure!(
        stage.parent() == Some(directory.as_path())
            && stage
                .file_name()
                .is_some_and(|name| name.as_encoded_bytes().starts_with(b"stage."))
            && staged.file_name().is_some_and(|name| name == "kade"),
        "Run the upgrade with server install over SSH"
    );
    check_directory(&directory, DirectoryAccess::Private)?;
    check_directory(stage, DirectoryAccess::Private)?;

    let _upload_lock = kade_paths::wait_for_lock(&directory.join("upgrade.lock"))?;
    let _service_lock = file::lock()?;
    let executable = directory.join("kade");
    let installed = fingerprint(&executable)?;
    let incoming = fingerprint(&staged)?.context("Cannot find the staged executable")?;
    let same = installed == Some(incoming);
    let receipt = upload.authorize(&directory, stage, installed, incoming)?;

    let definition = definition()?;
    check_config_directories(&definition)?;
    let before = definition.read()?;
    let service = render(&executable)?;
    ensure!(
        before.as_deref().is_none_or(|contents| contents == service),
        "Refusing to change {UNIT} because it does not match this upload"
    );
    let active = check_unit(&definition, before.as_deref())?;
    let runtime = kade_paths::workspace_dir().context("Missing systemd workspace directory")?;
    let workspace = Workspace::try_new(runtime.join("tty.sock"))?;
    if same && active {
        verify_active(&workspace, &executable)?;
        save_receipt(receipt.as_ref())?;
        install(
            &definition,
            before.as_deref(),
            &service,
            startup,
            Output::Human,
        )?;
        println!(
            "Kade user service is already running {}",
            executable.display()
        );
        return Ok(());
    }
    ensure!(
        !active,
        "Stop the Kade user service before replacing the executable"
    );

    {
        kade_paths::private_directory(&runtime)?;
        let _workspace = kade_paths::lock(&runtime.join("lock"))
            .context("Stop the Kade workspace before replacing the executable")?;
        ensure!(
            !workspace.ready(Instant::now() + Duration::from_secs(3))?,
            "Stop the Kade workspace before replacing the executable"
        );
        if !same {
            File::open(&staged)?.sync_all()?;
        }
        save_receipt(receipt.as_ref())?;
        if !same {
            if installed.is_some() {
                let backup = kade_paths::private_tempdir_in(&directory, "backup.")?;
                fs::hard_link(&executable, backup.path().join("kade"))?;
                File::open(backup.path())?.sync_all()?;
                File::open(&directory)?.sync_all()?;
                let backup = backup.keep().join("kade");
                eprintln!("Previous Kade executable saved at {}", backup.display());
                fs::rename(&staged, &executable)?;
            } else {
                fs::hard_link(&staged, &executable)?;
            }
            File::open(&directory)?.sync_all()?;
        }
    }

    install(
        &definition,
        before.as_deref(),
        &service,
        startup,
        Output::Human,
    )?;
    verify_active(&workspace, &executable)?;
    println!("Kade user service is running {}", executable.display());
    Ok(())
}

impl ManagedUpload {
    fn authorize(
        self,
        directory: &Path,
        stage: &Path,
        installed: Option<Digest>,
        incoming: Digest,
    ) -> Result<Option<Receipt>> {
        let same = installed == Some(incoming);
        let expected = match self {
            Self::Replace(previous) => {
                ensure!(
                    same || installed == Some(previous),
                    "The installed executable does not match --replace-binary"
                );
                return Ok(None);
            }
            Self::Signed(expected) => expected,
        };

        let actual = if let Some(digest) = installed {
            let evidence = read_evidence(&receipt_path(directory, digest))?;
            SignedInstall::inspected(digest, evidence.as_deref().unwrap_or_default())?
        } else {
            SignedInstall::Fresh
        };
        ensure!(
            actual == expected,
            "The installed release changed after inspection. Repeat the channel install"
        );
        ensure!(
            same || !matches!(expected, SignedInstall::Unrecorded(_)),
            "The installed executable has no signed release record"
        );
        let evidence = read_evidence(&stage.join("release.json"))?
            .context("Cannot find the staged signed release record")?;
        Ok(Some(Receipt {
            path: receipt_path(directory, incoming),
            evidence,
        }))
    }
}

fn check_config_directories(definition: &Definition) -> Result<()> {
    for path in definition.path.ancestors().skip(1).take(3) {
        match check_directory(path, DirectoryAccess::OwnerWritable) {
            Err(error)
                if error
                    .downcast_ref::<io::Error>()
                    .is_some_and(|error| error.kind() == ErrorKind::NotFound) => {}
            result => result?,
        }
    }
    Ok(())
}

fn check_directory(path: &Path, access: DirectoryAccess) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    let mode = metadata.mode() & 0o7777;
    ensure!(
        metadata.is_dir()
            && metadata.uid() == getuid().as_raw()
            && match access {
                DirectoryAccess::Private => mode == 0o700,
                DirectoryAccess::OwnerWritable => mode & 0o022 == 0,
            },
        "Expected a safe directory owned by the SSH user at {}",
        path.display()
    );
    Ok(())
}

fn fingerprint(path: &Path) -> Result<Option<Digest>> {
    let Some(mut file) = kade_paths::open_private(path)? else {
        return Ok(None);
    };
    ensure!(
        file.metadata()?.mode() & 0o7777 == 0o700,
        "Expected an uploaded executable with mode 0700 at {}",
        path.display()
    );
    Ok(Some(Digest::read(&mut file)?))
}

fn receipt_path(directory: &Path, executable: Digest) -> PathBuf {
    directory.join(format!("release.{executable}.json"))
}

fn read_evidence(path: &Path) -> Result<Option<Vec<u8>>> {
    let evidence = kade_paths::read_private(path, Feed::MAX_RECORD_BYTES).with_context(|| {
        format!(
            "Cannot read the signed release record at {}",
            path.display()
        )
    })?;
    ensure!(
        evidence.as_ref().is_none_or(|bytes| !bytes.is_empty()),
        "Empty signed release record at {}",
        path.display()
    );
    Ok(evidence)
}

fn save_receipt(receipt: Option<&Receipt>) -> Result<()> {
    if let Some(Receipt { path, evidence }) = receipt {
        match read_evidence(path)? {
            Some(before) if &before == evidence => {}
            Some(_) => kade_paths::replace_private(path, |writer| writer.write_all(evidence))?,
            None => kade_paths::install_private(path, evidence)?,
        }
    }
    Ok(())
}

fn check_unit(definition: &Definition, before: Option<&str>) -> Result<bool> {
    let properties = file::output(systemctl().args([
        "show",
        "--all",
        "--property=Id,LoadState,FragmentPath,DropInPaths,ActiveState",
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
        property("Id") == Some(UNIT)
            && property("DropInPaths") == Some("")
            && match property("LoadState") {
                Some("not-found") => fragment.is_empty(),
                Some("loaded") => before.is_some() && !fragment.is_empty(),
                _ => false,
            },
        "Refusing to change {UNIT} because systemd loads a different service or drop-ins"
    );
    match property("ActiveState") {
        Some("inactive" | "failed") => Ok(false),
        Some("active") => Ok(true),
        _ => {
            anyhow::bail!("Wait for the Kade user service to stop before replacing the executable")
        }
    }
}

fn verify_active(workspace: &Workspace, executable: &Path) -> Result<()> {
    let pid = file::output(systemctl().args(["show", "--property=MainPID", "--value", UNIT]))?;
    let pid: u32 = pid
        .trim()
        .parse()
        .context("Invalid PID for the Kade user service")?;
    ensure!(pid != 0, "The Kade user service did not start");
    let running = fs::metadata(format!("/proc/{pid}/exe"))
        .context("Cannot inspect the Kade service process")?;
    let installed = fs::metadata(executable)?;
    ensure!(
        (running.dev(), running.ino()) == (installed.dev(), installed.ino()),
        "The Kade user service is running a different executable"
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    while !workspace.ready(deadline)? {
        ensure!(
            Instant::now() < deadline,
            "The Kade user service did not open the workspace"
        );
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}
